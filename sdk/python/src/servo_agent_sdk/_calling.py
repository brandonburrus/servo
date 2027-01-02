"""How the functions of the developer are called, and told to stop."""

from __future__ import annotations

import asyncio
import contextvars
import functools
import inspect
import threading
from collections.abc import Callable
from typing import Any, TypeVar

T = TypeVar("T")

# How long a function that was told to stop may still take.
TO_STOP_SECONDS = 2.0


class Stop:
    """Says that a call is to stop, to the function in its thread and to the one who waits."""

    def __init__(self) -> None:
        self.event = threading.Event()
        self.asked: asyncio.Future[None] = asyncio.get_running_loop().create_future()

    def __call__(self) -> None:
        self.event.set()
        if not self.asked.done():
            self.asked.set_result(None)


class Stopped(Exception):
    """A call was stopped, so what it comes to does not count."""


def is_async(function: Callable[..., Any]) -> bool:
    while isinstance(function, functools.partial):
        function = function.func
    if inspect.isroutine(function):
        return inspect.iscoroutinefunction(function)
    return inspect.iscoroutinefunction(type(function).__call__)


async def call(function: Callable[..., Any], stop: Stop, *given: Any) -> Any:
    """Call `function`, in a thread of its own unless it is `async`. It raises `Stopped` once `stop`
    says so and the function had a moment to end."""
    if stop.asked.done():
        raise Stopped
    function = functools.partial(function, *given)
    isolated = is_async(function)

    async def work() -> Any:
        made = function() if isolated else await _in_thread(function)
        return await made if inspect.isawaitable(made) else made

    task = asyncio.ensure_future(work())
    try:
        await asyncio.wait({task, stop.asked}, return_when=asyncio.FIRST_COMPLETED)
        if stop.asked.done():
            if isolated:
                task.cancel()
            await asyncio.wait({task}, timeout=TO_STOP_SECONDS)
            raise Stopped
        if task.cancelled():
            raise RuntimeError("the function canceled itself")
        return task.result()
    finally:
        # Whoever waited for this is gone.
        stop.event.set()
        if not task.done():
            task.cancel()
        elif not task.cancelled():
            # So that nobody is told that its error was not looked at.
            task.exception()


async def result_of(work: asyncio.Future[T]) -> T:
    """Wait for `work`, which goes on when this is canceled. Since Python 3.14 `asyncio.shield` logs
    an error that comes after that."""
    work.add_done_callback(lambda one: one.cancelled() or one.exception())
    await asyncio.wait({work})
    return work.result()


def _in_thread(function: Callable[[], Any]) -> asyncio.Future[Any]:
    """Call `function` in a thread that keeps no program from ending, as those of a pool do."""
    loop = asyncio.get_running_loop()
    done: asyncio.Future[Any] = loop.create_future()

    def settle(value: Any, error: Any) -> None:
        if done.done():
            return
        if error is None:
            done.set_result(value)
        elif isinstance(error, Exception) and not isinstance(error, StopIteration):
            done.set_exception(error)
        else:
            # Those cannot be raised where it is waited for, or would end the program there.
            done.set_exception(RuntimeError(f"the function raised {error!r}"))

    def run() -> None:
        value, error = None, None
        try:
            value = function()
        except BaseException as raised:
            error = raised
        try:
            loop.call_soon_threadsafe(settle, value, error)
        except RuntimeError:
            pass  # The loop is closed, so nobody waits.

    context = contextvars.copy_context()
    threading.Thread(target=context.run, args=(run,), name="servo-agent-call", daemon=True).start()
    return done
