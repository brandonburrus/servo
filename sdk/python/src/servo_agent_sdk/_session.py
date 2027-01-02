"""One conversation with an agent."""

from __future__ import annotations

import asyncio
import contextvars
import time
import typing
import weakref
from collections import deque
from collections.abc import AsyncIterator, Awaitable, Callable, Coroutine, Mapping, Sequence
from dataclasses import dataclass
from typing import (
    Any,
    Generic,
    TypeVar,
)

from ._calling import Stop, Stopped, call, result_of
from ._errors import (
    AgentError,
    LimitError,
    Misfit,
    MisfitError,
    RefusedError,
    RunFailedError,
    RunInterruptedError,
    SessionGoneError,
)
from ._hooks import Hooks, RunEnd, answer_hook
from ._json_schema import plain, strict, without_nulls
from ._options import (
    Limits,
    OnPermission,
    OnQuestion,
    Permission,
    Question,
    Refuse,
    WireReply,
    together,
    wire_reply,
)
from ._program import Program
from ._result import RunResult, Spent, Usage
from ._shape import DoesNotFit, Shape, shape_of
from ._tool import Tool, log, run_tool

T = TypeVar("T")

# How long what a run started may take to stop after it, before the next can begin.
_TO_REST_SECONDS = 10.0
# How long until it is tried again.
_NEXT_TRY_SECONDS = 0.05
# How long the hook `run_end` may take, which is as long as Servo waits for the others.
_TO_HOOK_SECONDS = 60.0


@dataclass(frozen=True)
class Text:
    """More of what the model writes."""

    text: str


@dataclass(frozen=True)
class Thinking:
    """More of what the model thinks, for one that says."""

    text: str


@dataclass(frozen=True)
class Command:
    """The model runs a command."""

    line: str
    about: str
    """What it does, in the model's words."""


@dataclass(frozen=True)
class Output:
    """The command is done."""

    text: str
    """What it printed."""
    exit_code: int | None
    """How it exited. `None` for one that was stopped."""


@dataclass(frozen=True)
class Again:
    """A request failed and is sent again, so the text since the last command comes anew."""


RunEvent = Text | Thinking | Command | Output | Again
"""Something that happens during a run."""


@dataclass(frozen=True)
class With:
    """What a session is opened with, beside its description."""

    limits: Limits
    tools: Sequence[Tool]
    on_permission: OnPermission | None
    on_question: OnQuestion | None
    hooks: Hooks
    context: Any


class RunStream(Generic[T]):
    """A message that is being answered. Go through what happens with `async for`, and get the
    result with `result`. Leaving the loop before its end interrupts the run."""

    def __init__(self, run: _Run, work: Coroutine[Any, Any, RunResult[T]]) -> None:
        self._run = run
        self._task = asyncio.ensure_future(work)
        # So that nobody is told of an error that nobody asked for.
        self._task.add_done_callback(lambda task: task.cancelled() or task.exception())
        self._task.add_done_callback(lambda _: run.is_done())

    async def result(self) -> RunResult[T]:
        """Wait for the result, also without hearing what happens. It raises an `AgentError` that
        says why when there is no answer. Canceling this interrupts the run."""
        try:
            return await result_of(self._task)
        except asyncio.CancelledError:
            self._run.stops()
            raise

    def interrupt(self) -> None:
        """Stop it, with the tools, agents, and jobs that work on it. Its result is then a
        `RunInterruptedError`. One that is over stays as it is."""
        self._run.stops()

    async def __aiter__(self) -> AsyncIterator[RunEvent]:
        run = self._run
        try:
            while True:
                if run.events:
                    yield run.events.popleft()
                elif run.is_over:
                    return
                else:
                    run.news.clear()
                    await run.news.wait()
        finally:
            run.stops()


class _Run:
    """A run of a session, from its message to its result."""

    def __init__(self) -> None:
        loop = asyncio.get_running_loop()
        self.events: deque[RunEvent] = deque()
        self.news = asyncio.Event()
        # What came of it, once the model is done.
        self.over: asyncio.Future[_Finished] = loop.create_future()
        # Settles once somebody wants it to stop.
        self.stopped: asyncio.Future[None] = loop.create_future()
        # What stops it once it is sent.
        self.interrupts: Callable[[], None] | None = None
        # The text of the last whole reply.
        self.answer = ""
        # The last thing that went wrong.
        self.problem: str | None = None
        self.is_sent = False
        # The model is done with it, and only what it used is still to be known.
        self.is_settling = False
        self.is_over = False

    def tells(self, event: RunEvent) -> None:
        self.events.append(event)
        self.news.set()

    def ends(self, how: _Finished | AgentError) -> None:
        if self.over.done():
            return
        if isinstance(how, AgentError):
            self.over.set_exception(how)
            # Whoever asks for the result hears of it.
            self.over.exception()
        else:
            self.over.set_result(how)

    def stops(self) -> None:
        """Have it stop, before it is sent or after."""
        if self.is_over or self.stopped.done():
            return
        self.stopped.set_result(None)
        if self.interrupts is not None:
            self.interrupts()

    def is_done(self) -> None:
        """Nothing more happens."""
        self.is_over = True
        self.news.set()


@dataclass(frozen=True)
class _Finished:
    # The text of the last reply.
    text: str
    # What came of the shape that was asked for.
    result: Mapping[str, Any] | None
    usage: Usage


class Session:
    """One conversation with an agent, from `agent.session()`. It goes on until it is closed or the
    program ends, and up to 64 can be open at once, so close each when you are done with it.
    `async with agent.session() as session:` does that by itself.

    It belongs to the event loop that it was opened in.
    """

    def __init__(self, live: _Live, needs: object) -> None:
        self._live = live
        # What must not go before this.
        self._needs = needs
        self._unused = weakref.finalize(self, live.let_go)
        # With the program goes its `servo` too.
        self._unused.atexit = False  # type: ignore[misc]

    @property
    def id(self) -> str:
        """What names it, for `resume`."""
        return self._live.id

    @typing.overload
    async def run(self, text: str) -> RunResult[str]: ...
    @typing.overload
    async def run(self, text: str, *, output: type[T]) -> RunResult[T]: ...
    @typing.overload
    async def run(self, text: str, *, output: Any) -> RunResult[Any]: ...
    async def run(self, text: str, *, output: Any = None) -> RunResult[Any]:
        """Say `text`, and wait for the result. Only one message is answered at a time, so this
        waits for one that is being answered. It raises an `AgentError` that says why when there is
        no answer. Canceling it interrupts the run.

        Args:
            text: What is said.
            output: What the answer looks like: a type, such as a dataclass or a model of Pydantic,
                or a JSON Schema. The model has to support structured output. It is told of limits,
                such as the least that a number may be, in words. Pydantic checks the answer against
                them too.
        """
        return await self._live.run(text, _shape(output), self).result()

    def stream(self, text: str) -> RunStream[str]:
        """Say `text`, and hear what happens until the result is there."""
        return self._live.run(text, None, self)

    async def interrupt(self) -> None:
        """Stop what is being answered, with the tools, agents, and jobs that work on it."""
        await self._live.interrupt()

    async def close(self) -> None:
        """End it, and wait until it has."""
        self._unused.detach()
        await self._live.close()


def _shape(output: Any) -> Shape | None:
    if output is None:
        return None
    if isinstance(output, Mapping):
        return Shape(dict(output), lambda value: value)
    return shape_of(output, "the answer")


class Opening:
    """A session that is being opened: `await` it, or use it in `async with`, which closes it."""

    def __init__(self, opens: Callable[[], Awaitable[Session]]) -> None:
        self._opens = opens
        self._session: Session | None = None

    def __await__(self) -> typing.Generator[Any, None, Session]:
        return self._opens().__await__()

    async def __aenter__(self) -> Session:
        self._session = await self._opens()
        return self._session

    async def __aexit__(self, *_: object) -> None:
        if self._session is not None:
            await self._session.close()


def stream_later(opens: Callable[[], Awaitable[Session]], text: str, output: Any) -> RunStream[Any]:
    """A run of a session of its own, which is opened for it and closed after."""
    run = _Run()
    shape = _shape(output)

    async def closes(opening: asyncio.Future[Session]) -> None:
        try:
            await (await opening).close()
        except Exception:
            pass  # Whoever waits for the run hears why there is no session.

    async def work() -> RunResult[Any]:
        opening = asyncio.ensure_future(opens())
        try:
            # One that is stopped does not wait for a `servo` that starts.
            either: set[asyncio.Future[Any]] = {opening, run.stopped}
            await asyncio.wait(either, return_when=asyncio.FIRST_COMPLETED)
            if run.stopped.done():
                raise RunInterruptedError
            session = opening.result()
            inner = session._live.run(text, shape, session)
            run.interrupts = inner.interrupt
            async for event in inner:
                run.tells(event)
            return await inner.result()
        finally:
            closing = asyncio.ensure_future(closes(opening))
            _kept.add(closing)
            closing.add_done_callback(_kept.discard)
            if opening.done():
                await result_of(closing)

    return RunStream(run, work())


# An event loop itself holds on to no task.
_kept: set[asyncio.Future[Any]] = set()


class _Live:
    """A session as this program has it, whoever holds on to it. All of it happens in its loop."""

    def __init__(self, program: Program, handle: str, id: str, opened: With) -> None:
        self.id = id
        self._loop = asyncio.get_running_loop()
        # What was set where the session was opened holds in its functions too.
        self._context = contextvars.copy_context()
        self._program = program
        self._handle = handle
        self._with = opened
        # The run that goes on.
        self._current: _Run | None = None
        # The runs that are not over, in their order.
        self._runs: dict[_Run, None] = {}
        # Settles with the end of every run that was asked for.
        self._last: asyncio.Future[None] = self._loop.create_future()
        self._last.set_result(None)
        # An interrupt says not which run it is for, so the next one waits for it.
        self._interrupts: set[asyncio.Future[Any]] = set()
        # What stops each tool and hook that runs, by the number of its call.
        self._running: dict[int, Stop] = {}
        # What stops the hook `run_end`.
        self._ending: Stop | None = None
        # What stops the handler of each question that is up, by the id of the question.
        self._asking: dict[str, Stop] = {}
        # What the session had used when the last run ended.
        self._spent = Spent()
        # Why nothing more can be said.
        self._gone: str | None = None
        self._closing: asyncio.Future[None] | None = None

    @staticmethod
    async def begin(
        program: Program, opened: Mapping[str, Any], is_resumed: bool, made: With
    ) -> _Live:
        """Go on with the session that `program` has open as the handle in `opened`."""
        live = _Live(program, opened["handle"], opened["id"], made)
        program.listen(live._handle, live)
        try:
            await program.call_in(live._handle, "commands.offer")
            # From here on its events are heard.
            await program.call_in(live._handle, "open")
            if is_resumed:
                live._spent = await live._spending() or live._spent
            return live
        except BaseException:
            live.let_go()
            raise

    def _goes_on(self, work: Coroutine[Any, Any, None]) -> None:
        """Do `work` beside all else."""
        task = self._loop.create_task(work)
        _kept.add(task)
        task.add_done_callback(_kept.discard)

    def run(self, text: str, shape: Shape | None, holder: Session) -> RunStream[Any]:
        if asyncio.get_running_loop() is not self._loop:
            raise RuntimeError("a session belongs to the event loop that it was opened in")
        run = _Run()
        before, turn = self._last, self._loop.create_future()
        # One that is stopped while it waits is over before those ahead of it.
        self._last = turn
        self._runs[run] = None

        async def work() -> RunResult[Any]:
            try:
                # `holder` is here, so that nobody thinks that the session is not used.
                return await self._perform(run, text, shape, before, holder)
            finally:
                self._runs.pop(run, None)
                before.add_done_callback(lambda _: turn.set_result(None))

        return RunStream(run, work())

    async def _perform(
        self,
        run: _Run,
        text: str,
        shape: Shape | None,
        before: asyncio.Future[None],
        holder: Session,
    ) -> RunResult[Any]:
        await asyncio.wait({before, run.stopped}, return_when=asyncio.FIRST_COMPLETED)
        if run.stopped.done():
            raise RunInterruptedError
        if self._interrupts:
            await asyncio.wait(set(self._interrupts))
        self._current = run
        try:
            schema = None if shape is None else plain(shape.schema)
            await self._send(run, text, schema and strict(schema))
            finished = await run.over
            answer: Any = finished.text
            if shape is not None:
                answer = _typed(finished, shape, schema)
            return RunResult(answer, finished.usage, holder.id)
        finally:
            # One that was canceled without `interrupt`, as when the event loop ends.
            if run.is_sent and not run.over.done():
                self._program.tell(
                    "session.interrupt", {"handle": self._handle, "params": {"run": True}}
                )
            if self._current is run:
                self._current = None

    async def _send(self, run: _Run, text: str, schema: Mapping[str, Any] | None) -> None:
        opened = self._with
        limits = opened.limits
        seconds = limits.seconds
        asks = opened.on_permission or opened.on_question
        terms = {
            "limits": limits._spend(),
            "max_time_ms": None if seconds is None else round(seconds * 1000),
            "on_ask": "wait" if asks else "refuse",
            "output_schema": schema,
        }
        give_up = time.monotonic() + _TO_REST_SECONDS
        while True:
            if self._gone is not None:
                raise SessionGoneError(self._gone)
            if run.stopped.done():
                raise RunInterruptedError
            try:
                await self._program.call_in(self._handle, "send", {"text": text, "terms": terms})
                break
            except RefusedError as error:
                # What the last run started is still being stopped.
                if error.code != "busy" or time.monotonic() > give_up:
                    raise
                await asyncio.sleep(_NEXT_TRY_SECONDS)
        run.is_sent = True
        run.interrupts = lambda: self._goes_on(self._interrupt_quietly())
        if run.stopped.done():
            run.interrupts()

    async def interrupt(self) -> None:
        first = next(iter(self._runs), None)
        if first is not None and not first.is_sent:
            # It is not sent, or is stopped right after.
            first.stops()
        else:
            await self._interrupt()

    async def _interrupt(self) -> None:
        stopping = asyncio.ensure_future(
            self._program.call_in(self._handle, "interrupt", {"run": True})
        )
        self._interrupts.add(stopping)
        stopping.add_done_callback(self._interrupts.discard)
        await stopping

    async def _interrupt_quietly(self) -> None:
        try:
            await self._interrupt()
        except AgentError:
            pass

    async def close(self) -> None:
        if self._closing is None:
            self._closing = asyncio.ensure_future(self._close())
        await result_of(self._closing)

    async def _close(self) -> None:
        is_open = self._gone is None
        self._ended("it was closed")
        self._program.forget(self._handle)
        if is_open and not self._program.is_over:
            await self._program.call("sessions.close", self._program.closing(self._handle))

    def let_go(self) -> None:
        """End it without waiting for that, from any thread."""
        self._program.forget(self._handle)
        if self._gone is None:
            self._program.tell("sessions.close", self._program.closing(self._handle))

    # These two are called on the thread that reads.

    def hears(self, method: str, params: Any, id: Any) -> None:
        self._in_loop(self._heard, method, params, id)

    def ends(self, why: str | None) -> None:
        self._in_loop(self._ended, why)

    def _in_loop(self, function: Callable[..., None], *given: Any) -> None:
        try:
            self._loop.call_soon_threadsafe(function, *given, context=self._context)
        except RuntimeError:
            # The loop is closed, and with it nobody is there any more.
            self.let_go()

    def _heard(self, method: str, params: Any, id: Any) -> None:
        if method == "event":
            if params["type"] == "event":
                self._event(params["event"])
        elif method == "command.run":
            self._goes_on(self._tool(id, params, self._runs_as(params["call"])))
        elif method == "hook.run":
            self._goes_on(self._hook(id, params, self._runs_as(params["call"])))
        elif method == "command.cancel":
            stop = self._running.get(params["call"])
            if stop is not None:
                stop()
        elif id is not None:
            self._program.refuse(id, f"no session.{method} here", -32601)

    def _ended(self, why: str | None) -> None:
        if self._gone is not None:
            return
        run = self._current
        self._gone = why or (run and run.problem) or "it has ended"
        if run is not None and not run.is_settling:
            run.ends(SessionGoneError(self._gone))
        self._asks_nothing()
        for stop in (*self._running.values(), self._ending):
            if stop is not None:
                stop()

    def _runs_as(self, number: int) -> Stop:
        """What stops the call `number`. It is there at once, since what stops it can be next."""
        stop = self._running[number] = Stop()
        return stop

    async def _tool(self, id: Any, asked: Mapping[str, Any], stop: Stop) -> None:
        try:
            done = await run_tool(self._with.tools, asked, self._with.context, stop)
            self._program.answer(id, done)
        finally:
            self._running.pop(asked["call"], None)

    async def _hook(self, id: Any, asked: Mapping[str, Any], stop: Stop) -> None:
        try:
            answer = await answer_hook(self._with.hooks, asked, self._with.context, stop)
            self._program.answer(id, answer)
        except Exception as error:
            if not isinstance(error, Stopped):
                log.exception("a hook failed")
            self._program.refuse(id, "the hook failed")
        finally:
            self._running.pop(asked["call"], None)

    async def _spending(self) -> Spent | None:
        """What the session and all below it used so far, when that is known."""
        try:
            report = (await self._program.call_in(self._handle, "spending")).get("report")
            return Spent.of(report) if report else None
        except AgentError:
            return None

    async def _is_over(
        self, run: _Run, error: AgentError | None, result: Mapping[str, Any] | None
    ) -> None:
        """The run is over. Say so once the program knows what it used, and its hook is done."""
        text = run.answer
        now = await self._spending() or self._spent
        usage = now.since(self._spent)
        self._spent = now
        hook = self._with.hooks.run_end
        if hook is not None:
            output = None if error else text
            stop = self._ending = Stop()
            late = self._loop.call_later(_TO_HOOK_SECONDS, stop)
            try:
                await call(hook, stop, RunEnd(output, error, usage, self._with.context))
            except Stopped:
                log.error("the hook run_end was stopped")
            except Exception:
                log.exception("the hook run_end failed")
            finally:
                late.cancel()
                self._ending = None
        run.ends(error or _Finished(text, result, usage))

    def _asks_nothing(self) -> None:
        """Nothing that was asked is waited for any more."""
        for id in list(self._asking):
            self._is_settled(id)

    def _is_settled(self, id: str) -> None:
        """The question `id` is answered, or taken back."""
        stop = self._asking.pop(id, None)
        if stop is not None:
            stop()

    def _event(self, event: Mapping[str, Any]) -> None:
        kind = event["type"]
        if kind == "permission.requested":
            self._goes_on(self._permission(event, self._asks(event["permission_id"])))
        elif kind == "question.requested":
            self._goes_on(self._question(event, self._asks(event["question_id"])))
        # Nobody here can say yes to these.
        elif kind == "approval.requested":
            self._replies({"approval_id": event["approval_id"], "decision": "deny"})
        elif kind == "grant.requested":
            self._replies({"grant_id": event["grant_id"], "decision": "deny"})
        elif kind == "permission.resolved":
            self._is_settled(event["permission_id"])
        elif kind == "question.resolved":
            self._is_settled(event["question_id"])
        elif self._current is not None:
            self._run_event(self._current, kind, event)

    def _run_event(self, run: _Run, kind: str, event: Mapping[str, Any]) -> None:
        if kind == "model.delta":
            if event.get("reasoning"):
                run.tells(Thinking(event["reasoning"]))
            if event.get("text"):
                run.tells(Text(event["text"]))
        elif kind == "model.retry":
            run.tells(Again())
        elif kind == "model.error":
            run.problem = event["message"]
        elif kind == "model.response":
            blocks = event["blocks"]
            run.answer = "".join(one["text"] for one in blocks if one["type"] == "text")
        elif kind == "tool.started":
            run.tells(Command(event["command"], event["description"]))
        elif kind == "tool.finished":
            run.tells(Output(event["output_inline"], event.get("exit_code")))
        elif kind == "run.ended":
            reason, result = event["reason"], event.get("result")
            error = None
            if reason != "completed":
                error, result = _why(reason, event.get("stopped_by"), run.problem), None
            run.is_settling = True
            self._asks_nothing()
            self._goes_on(self._is_over(run, error, result))

    def _asks(self, id: str) -> Stop:
        stop = self._asking[id] = Stop()
        return stop

    async def _permission(self, event: Mapping[str, Any], stop: Stop) -> None:
        id = event["permission_id"]
        causes = [one["cause"] for one in event.get("items") or ()]
        about = tuple(line for one in causes if one["type"] == "start" for line in one["about"])
        handler = self._with.on_permission
        asked = Permission(event["line"], about, self._with.context, stop.event)
        decision: Any = False
        if handler is not None:
            try:
                decision = await call(handler, stop, asked)
            except Stopped:
                return
            except Exception:
                # One that raises did not say yes.
                log.exception("on_permission failed")
        reason = str(decision.reason) if isinstance(decision, Refuse) else None
        answer = "once" if decision is True else {"deny": {"reason": reason}}
        self._replies({"permission_id": id, "answer": answer})

    async def _question(self, event: Mapping[str, Any], stop: Stop) -> None:
        id = event["question_id"]
        steps = event.get("steps") or ()
        reply: WireReply
        try:
            if steps:
                # One after the other, as a person is asked.
                reply = together([await self._answer_of(step, stop) for step in steps])
            else:
                reply = await self._answer_of(event, stop)
        except Stopped:
            return
        try:
            await self._program.call_in(self._handle, "answer", {"question_id": id, "reply": reply})
        except AgentError:
            # One that was answered or taken back meanwhile is refused, and so is this then. Any
            # other must not be waited for.
            self._replies({"question_id": id, "reply": "unavailable"})

    async def _answer_of(self, one: Mapping[str, Any], stop: Stop) -> WireReply:
        handler = self._with.on_question
        if handler is None:
            return "unavailable"
        choices, multiple = tuple(one.get("choices") or ()), bool(one.get("multiple"))
        asked = Question(one["question"], choices, multiple, self._with.context, stop.event)
        try:
            return wire_reply(await call(handler, stop, asked), choices, multiple)
        except Stopped:
            raise
        except Exception:
            log.exception("on_question failed")
            return "unavailable"

    def _replies(self, answer: Mapping[str, Any]) -> None:
        """One that was answered or taken back meanwhile is refused, and nobody waits for it."""
        self._program.tell("session.answer", {"handle": self._handle, "params": answer})


def _typed(finished: _Finished, shape: Shape, schema: Mapping[str, Any] | None) -> Any:
    """What an answer is that was asked for as `shape`, which is `schema` once it is plain."""
    result = finished.result
    if not result:
        raise RunFailedError("the answer was not checked")
    if not result["valid"] or "value" not in result:
        errors: list[Misfit] = [
            Misfit(one["path"], one["message"]) for one in result.get("errors") or ()
        ]
        raise MisfitError(result.get("answer") or finished.text, errors)
    try:
        return shape.read(without_nulls(result["value"], schema))
    except DoesNotFit as error:
        raise MisfitError(finished.text, error.errors) from error.__cause__


def _why(reason: str, by: Mapping[str, Any] | None, problem: str | None) -> AgentError:
    """Why a run has no answer that ended for `reason`."""
    if reason == "interrupted":
        return RunInterruptedError()
    if by:
        return (
            LimitError(by["reason"]) if by.get("kind") == "limit" else RunFailedError(by["reason"])
        )
    return RunFailedError(problem or "the model gave no answer")
