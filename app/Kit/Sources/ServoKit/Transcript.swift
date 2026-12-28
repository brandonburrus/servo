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
    /// The oldest block there is, which older ones are asked for by.
    public var oldest: Servo.BlockId? { blocks.first?.block.id }

    /// The blocks that wait for the owner, the oldest first.
    var waiting: [Servo.Block] { asking.sorted().compactMap(block) }

    /// The last thing the owner said at or before the row `at`.
    public func question(before at: Int) -> Int? {
        rows.prefix(at + 1).lastIndex {
            if case .block(let block, _, _) = $0.content, case .user = block.content {
                true
            } else {
                false
            }
        }
    }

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
        blocks = page.map(held).sorted { $0.block.order < $1.block.order }
        hasOlder = older
        rows = Rows.of(blocks, open: open)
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
        if let at = place(of: block.order) {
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
        revision += 1
        blocks[at].revision = revision
        redraw(at)
    }

    func remove(_ id: Servo.BlockId) {
        guard let order = id.order, let at = place(of: order) else { return }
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
        return Held(block: block, revision: revision)
    }

    /// Bring the row of the block `at` up to date, without going through all when it stays alone.
    private func redraw(_ at: Int) {
        let held = blocks[at]
        let id = Row.ID(order: held.block.order, isFold: false)
        guard held.block.isShown, let row = rows.lastIndex(where: { $0.id == id }),
            rows[row].isInside == held.block.isFolded, !held.block.isFolded
        else { return lay() }
        rows[row] = Rows.row(held, open, isInside: false)
        tell(.row(row))
    }

    private func lay() {
        let old = rows
        rows = Rows.of(blocks, open: open)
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
