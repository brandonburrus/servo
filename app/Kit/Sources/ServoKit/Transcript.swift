import ServoProtocol

/// What changed in the rows of a conversation.
public enum RowsChange: Equatable, Sendable {
    /// They are others altogether.
    case all
    /// From `at` on, `removed` rows gave way to `added` others.
    case replaced(at: Int, removed: Int, added: Int)
    /// This one says something else.
    case row(Int)
}

@MainActor public protocol TranscriptWatcher: AnyObject {
    func rowsChanged(_ change: RowsChange)
}

/// The blocks of a conversation that are loaded, and the rows that show them.
@MainActor public final class Transcript {
    public private(set) var rows: [Row] = []
    /// Whether there are blocks before the first one.
    public private(set) var hasOlder = false
    /// Changes whenever the blocks do.
    public private(set) var revision = 0

    private var blocks: [Held] = []
    /// Where those are that wait for the owner.
    private var asking: Set<UInt64> = []
    private var open: Set<Row.ID> = []
    private var watchers: [ObjectIdentifier: Watcher] = [:]

    /// How much shows.
    public var detail = Detail() {
        didSet {
            guard detail != oldValue else { return }
            for at in blocks.indices { touch(at) }
            rows = Rows.of(blocks, open: open, commands, detail)
            tell(.all)
        }
    }

    /// Whether quick commands and the lines of a thought stay long enough to be read.
    public var holds = false
    /// Whether the text of a reply comes evenly.
    public var isEven = false
    var now: () -> Double = {
        ContinuousClock.now.duration(to: Transcript.began) / .seconds(-1)
    }
    private static let began = ContinuousClock.now
    private var commands = Pace.Commands()
    private var thought: Pace.Thought?
    private var text: Pace.Text?
    private var waiter: (due: Double, task: Task<Void, Never>)?

    private struct Watcher {
        weak var it: (any TranscriptWatcher)?
    }

    public init() {}

    public func watch(_ watcher: any TranscriptWatcher) {
        watchers[ObjectIdentifier(watcher)] = Watcher(it: watcher)
    }

    public func unwatch(_ watcher: any TranscriptWatcher) {
        watchers[ObjectIdentifier(watcher)] = nil
    }

    private func tell(_ change: RowsChange) {
        for watcher in watchers.values { watcher.it?.rowsChanged(change) }
    }

    // MARK: Reading

    public var isEmpty: Bool { blocks.isEmpty }
    /// Where the newest block stands.
    public var newest: UInt64? { blocks.last?.block.order }
    /// The oldest block there is, which older ones are asked for by.
    public var oldest: Servo.BlockId? { blocks.first?.block.id }

    /// The blocks that wait for the owner, the oldest first.
    var waiting: [Servo.Block] { asking.sorted().compactMap(block) }

    func block(_ order: UInt64) -> Servo.Block? {
        place(of: order).map { blocks[$0].block }
    }

    /// What `found` makes of the newest block it makes anything of.
    func lastBlock<Found>(_ found: (Servo.Block) -> Found?) -> Found? {
        for held in blocks.reversed() {
            if let it = found(held.block) { return it }
        }
        return nil
    }

    // MARK: Changing

    /// Show `blocks` as all there is.
    public func replay(_ blocks: [Servo.Block]) { show(blocks, older: false) }

    /// Show `page` in place of all there is. What was opened stays open.
    func show(_ page: [Servo.Block], older: Bool) {
        asking = []
        (commands, thought, text) = (.init(), nil, nil)
        blocks = page.map(held).sorted { $0.block.order < $1.block.order }
        hasOlder = older
        rows = Rows.of(blocks, open: open, commands, detail)
        tell(.all)
    }

    /// Put `page` before all there is.
    func put(older page: [Servo.Block], hasMore: Bool) {
        hasOlder = hasMore
        let first = blocks.first?.block.order ?? .max
        let new = page.filter { $0.order < first }.map(held)
        guard !new.isEmpty else { return }
        blocks.insert(contentsOf: new.sorted { $0.block.order < $1.block.order }, at: 0)
        lay()
    }

    func put(_ block: Servo.Block) {
        defer { wait() }
        let place = place(of: block.order)
        if text?.order == block.order { text = nil }
        if pace(block, isNew: place == nil), place != nil { lay() }
        if let at = place {
            blocks[at] = held(block)
            redraw(at)
            return
        }
        // It comes with its page when the owner gets there.
        if hasOlder, let first = blocks.first, block.order < first.block.order { return }
        let at = firstPlace(notBefore: block.order)
        blocks.insert(held(block), at: at)
        lay()
    }

    func grow(_ text: Servo.ViewText) {
        guard let order = text.id.order, let at = place(of: order) else { return }
        blocks[at].block.grow(text)
        defer { wait() }
        let block = blocks[at].block
        switch block.content {
        case .thought(let it) where block.state == .live:
            let isOpen = open.contains(Row.ID(order: order, isFold: false))
            // Only its line shows.
            guard think(order, it.markdown, at) || isOpen else { return }
        case .reply where isEven && block.state == .live && text.part == .markdown:
            if self.text?.order != order { self.text = Pace.Text(order) }
            self.text?.come(text.add.count, now())
            let isMore = self.text?.pass(now()) == true
            blocks[at].behind = self.text?.behind ?? 0
            guard isMore else { return }
        default: break
        }
        touch(at)
        if pace(block, isNew: false) { lay() } else { redraw(at) }
    }

    // MARK: Pace

    private func touch(_ at: Int) {
        revision += 1
        blocks[at].revision = revision
    }

    /// Follow what comes with the commands that are held. Returns whether that changes rows.
    private func pace(_ block: Servo.Block, isNew: Bool) -> Bool {
        guard holds else { return false }
        switch block.content {
        case .command, .shell:
            if isNew, block.folds, block.order > newest ?? 0 { commands.come(block.order, now()) }
            return false
        case .thought: return false
        // It is read now, or it is something to answer.
        default: return block.folds || !(block.isShown || block.waits) ? false : commands.end()
        }
    }

    /// Bring the line of a thought up to date. Returns whether another one shows.
    private func think(_ order: UInt64, _ markdown: String, _ at: Int) -> Bool {
        if thought?.order != order { thought = Pace.Thought(order) }
        let line = Pace.Thought.newest(of: markdown)
        // Without a hold each is shown as it comes.
        guard thought?.come(line, holds ? now() : .infinity) == true else { return false }
        blocks[at].line = thought?.line?.text
        return true
    }

    /// Go on with what was held long enough.
    func pass() {
        let now = now()
        defer { wait() }
        if thought?.pass(now) == true, let order = thought?.order, let at = place(of: order) {
            blocks[at].line = thought?.line?.text
            touch(at)
            redraw(at)
        }
        if text?.pass(now) == true, let text, let at = place(of: text.order) {
            blocks[at].behind = text.behind
            touch(at)
            redraw(at)
        }
        if commands.pass(now) { lay() }
    }

    /// When something is held no longer.
    var due: Double? { [commands.due, thought?.due, text?.due].compactMap(\.self).min() }

    private func wait() {
        guard let due else {
            waiter?.task.cancel()
            waiter = nil
            return
        }
        if let waiter, waiter.due == due { return }
        waiter?.task.cancel()
        let pause = max(due - now(), 0)
        waiter = (
            due,
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(pause))
                guard !Task.isCancelled else { return }
                self?.waiter = nil
                self?.pass()
            }
        )
    }

    func remove(_ id: Servo.BlockId) {
        guard let order = id.order, let at = place(of: order) else { return }
        if text?.order == order { text = nil }
        if thought?.order == order { thought = nil }
        blocks.remove(at: at)
        asking.remove(order)
        lay()
    }

    /// Open the row `at`, or close it.
    public func toggle(_ at: Int) {
        guard rows.indices.contains(at) else { return }
        let row = rows[at]
        switch row.content {
        case .block(let block, _, _):
            guard block.opens else { return }
            if open.remove(row.id) == nil { open.insert(row.id) }
        case .fold(let fold):
            guard fold.isOpen else {
                open.insert(row.id)
                break
            }
            // Any of its blocks may be the one that holds it open.
            let end = rows[(at + 1)...].firstIndex { !$0.isInside } ?? rows.endIndex
            open.remove(row.id)
            for inside in rows[(at + 1)..<end] {
                open.remove(Row.ID(order: inside.id.order, isFold: true))
            }
        }
        lay()
    }

    private func held(_ block: Servo.Block) -> Held {
        revision += 1
        if block.waits { asking.insert(block.order) } else { asking.remove(block.order) }
        var held = Held(block: block, revision: revision)
        if block.state == .live, case .thought(let it) = block.content {
            if thought?.order != block.order { thought = Pace.Thought(block.order) }
            _ = thought?.come(Pace.Thought.newest(of: it.markdown), holds ? now() : .infinity)
            held.line = thought?.line?.text
        } else if thought?.order == block.order {
            thought = nil
        }
        return held
    }

    /// Bring the row of the block `at` up to date, without going through all when it stays alone.
    private func redraw(_ at: Int) {
        let held = blocks[at]
        let id = Row.ID(order: held.block.order, isFold: false)
        let isFolded =
            held.block.isFolded && (!held.block.folds || detail.folds)
            && commands.shown != held.block.order
        guard held.block.isShown, let row = rows.lastIndex(where: { $0.id == id }),
            !rows[row].isInside, !isFolded
        else { return lay() }
        rows[row] = Rows.row(held, open, detail, isInside: false)
        tell(.row(row))
    }

    private func lay() {
        let old = rows
        rows = Rows.of(blocks, open: open, commands, detail)
        guard let change = Transcript.change(from: old, to: rows) else { return }
        tell(change)
    }

    /// What of `old` gave way to what of `new`, when anything did.
    public static func change(from old: [Row], to new: [Row]) -> RowsChange? {
        let least = min(old.count, new.count)
        var head = 0
        while head < least, old[head] == new[head] { head += 1 }
        var tail = 0
        while tail < least - head, old[old.count - 1 - tail] == new[new.count - 1 - tail] {
            tail += 1
        }
        let removed = old.count - head - tail
        let added = new.count - head - tail
        if removed == 0, added == 0 { return nil }
        if removed == 1, added == 1, old[head].id == new[head].id { return .row(head) }
        return .replaced(at: head, removed: removed, added: added)
    }

    private func firstPlace(notBefore order: UInt64) -> Int {
        // Nearly every change is at the end.
        if let last = blocks.last, last.block.order < order { return blocks.count }
        var low = 0
        var high = blocks.count
        while low < high {
            let middle = (low + high) / 2
            if blocks[middle].block.order < order { low = middle + 1 } else { high = middle }
        }
        return low
    }

    private func place(of order: UInt64) -> Int? {
        let at = firstPlace(notBefore: order)
        return at < blocks.count && blocks[at].block.order == order ? at : nil
    }
}

extension Row {
    public var isInside: Bool {
        if case .block(_, _, let isInside) = content { isInside } else { false }
    }
}
