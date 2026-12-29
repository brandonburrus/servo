import AppKit
import Observation
import ServoKit
import ServoProtocol
import SwiftUI

/// How the pointer looks over a place of the conversation.
enum Pointer {
    case arrow, text, hand

    var cursor: NSCursor {
        switch self {
        case .arrow: .arrow
        case .text: .iBeam
        case .hand: .pointingHand
        }
    }

    var style: PointerStyle {
        switch self {
        case .arrow: .default
        case .text: .horizontalText
        case .hand: .link
        }
    }
}

/// What stands over the conversation while it is read.
@Observable final class Reading {
    fileprivate(set) var isAway = false
    /// How many rows came since the owner scrolled away.
    fileprivate(set) var new = 0
    /// What the pointer looks like over it.
    fileprivate(set) var pointer = Pointer.arrow

    @ObservationIgnored fileprivate weak var reader: Reader?

    init() {}

    func goToEnd() { reader?.goToEnd() }
    /// The owner has seen what was new.
    func sent() { reader?.seen() }
    /// Follow what comes, from where the owner made room for it, or else from the end.
    func follow() { reader?.follow() }
    func forward(_ event: NSEvent) { reader?.table.keyDown(with: event) }
}

/// The rows of a conversation, in a table that draws only those in view.
final class Reader: NSObject {
    let conversation: Conversation
    let reading: Reading
    let table = ReaderTable()
    let scroll = ReaderScroll()
    private let scroller = ReaderScroller()
    /// Typing goes on in the field.
    var types: ((NSEvent) -> Void)?

    /// The rows that the table has, which are those of the transcript a moment ago.
    private var shown: [Row] = []
    private var width: CGFloat = 0

    private struct Height {
        var revision: Int
        var extra: Int
        var width: CGFloat
        var height: CGFloat
    }

    private var heights: [Row.ID: Height] = [:]
    private var layouts: [Row.ID: (of: Height, layout: RowLayout)] = [:]
    /// Counts what changes how a row looks and is not in it, such as colors that came.
    private var extras: [Row.ID: Int] = [:]
    private var costs: [Row.ID: String] = [:]
    private var failed: Failed?
    /// When the owner went to another window, and the newest block then.
    private var left: (at: Date, newest: UInt64)?
    /// The first block that came since, and what is said above it.
    private var since: (order: UInt64, time: String)?
    private var sinceRow: Row.ID?
    private var fades: Bool { !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }

    private var isMeasuring = false
    private var isScheduled = false
    private var lastTook = Duration.zero
    private var lastAt = ContinuousClock.now
    private let measuring = DispatchQueue(label: "servo.measuring", qos: .userInitiated)

    /// Whether it stays at the end.
    private var follows = true
    /// Whether the owner scrolled on past the end, where what comes next has room. It is still
    /// followed.
    private var isPast = false
    /// What floats over the conversation at its bottom takes this much.
    private var foot: CGFloat = 0
    /// Scrolling that is this class's own.
    private var isMoving = false
    /// The size of the clip view when it last moved.
    private var size = CGSize.zero

    // The selection, from where it began to where it ends.
    private struct Point: Equatable {
        var row: Row.ID
        var offset: Int
    }
    private var from: Point?
    private var to: Point?
    private var pressed: (row: Int, button: RowLayout.Button)?
    private var link: URL?
    private var unit = 1
    private var firstUnit: (Point, Point)?
    private var dragging: (timer: Timer, event: NSEvent)?
    /// Where the button went down, in the window.
    private var down = CGPoint.zero
    private weak var under: RowView?

    init(_ conversation: Conversation, _ reading: Reading) {
        self.conversation = conversation
        self.reading = reading
        super.init()
        reading.reader = self
        table.reader = self
        table.dataSource = self
        table.delegate = self
        let column = NSTableColumn(identifier: RowView.name)
        column.resizingMask = .autoresizingMask
        table.addTableColumn(column)
        table.headerView = nil
        table.style = .plain
        table.backgroundColor = .clear
        table.intercellSpacing = .zero
        table.selectionHighlightStyle = .none
        table.usesAutomaticRowHeights = false
        table.columnAutoresizingStyle = .uniformColumnAutoresizingStyle
        table.allowsColumnResizing = false
        table.setAccessibilityLabel("Conversation")
        scroll.documentView = table
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.verticalScroller = scroller
        scroll.scrollerStyle = .legacy
        scroll.autohidesScrollers = true
        scroll.automaticallyAdjustsContentInsets = false
        scroll.contentView.postsBoundsChangedNotifications = true
        scroll.contentView.postsFrameChangedNotifications = true
        let center = NotificationCenter.default
        center.addObserver(
            self, selector: #selector(scrolled), name: NSView.boundsDidChangeNotification,
            object: scroll.contentView)
        center.addObserver(
            self, selector: #selector(resized), name: NSView.frameDidChangeNotification,
            object: scroll.contentView)
        for name in [NSWindow.didResignKeyNotification, NSWindow.didBecomeKeyNotification] {
            center.addObserver(self, selector: #selector(windowChanged), name: name, object: nil)
        }
        conversation.transcript.holds = true
        conversation.transcript.isEven = fades
        conversation.transcript.watch(self)
    }

    func leave() {
        conversation.transcript.holds = false
        conversation.transcript.isEven = false
        conversation.transcript.unwatch(self)
        NotificationCenter.default.removeObserver(self)
        dragging?.timer.invalidate()
    }

    // MARK: Away

    @objc private func windowChanged(_ note: Notification) {
        guard let window = table.window, note.object as? NSWindow === window else { return }
        let isAway = note.name == NSWindow.didResignKeyNotification
        left = isAway ? (.now, conversation.transcript.newest ?? 0) : nil
    }

    fileprivate func seen() {
        since = nil
        markSince()
    }

    /// Say above the first row that came while the owner was away when that was.
    private func markSince() {
        if let left, let new = shown.first(where: { $0.id.order > left.newest }) {
            since = (new.id.order, left.at.formatted(date: .omitted, time: .shortened))
            self.left = nil
        }
        let at = since.flatMap { since in shown.firstIndex { $0.id.order >= since.order } }
        let now = at.map { shown[$0].id }
        guard now != sinceRow else { return }
        let old = sinceRow
        sinceRow = now
        for id in [old, now].compactMap(\.self) { if let at = index(of: id) { again(at) } }
    }

    // MARK: Changes

    /// The room that what floats over the conversation takes.
    func set(top: CGFloat, bottom: CGFloat) {
        guard scroll.contentInsets.top != top || foot != bottom else { return }
        foot = bottom
        scroll.foot = bottom
        makeRoom(top: top)
        if follows { settle() }
    }

    /// Let it scroll on past its end, until only a little of the last row is left.
    private func makeRoom(top: CGFloat) {
        let bottom = max(foot, clip.bounds.height - top - Reader.least)
        let old = scroll.contentInsets
        guard old.top != top || old.bottom != bottom else { return }
        let y = clip.bounds.minY
        moving {
            scroll.contentInsets = NSEdgeInsets(top: top, left: 0, bottom: bottom, right: 0)
            // They are added to the room above, most of which the scroller needs for itself.
            scroll.scrollerInsets = NSEdgeInsets(top: 0, left: 0, bottom: 12 - bottom, right: 0)
        }
        if !follows || isPast { move(to: y) }
    }

    /// How much of the last row stays in view.
    private static let least: CGFloat = 56

    /// Bring the costs at the end of each turn up to date.
    func costsChanged() {
        for (at, row) in shown.enumerated() {
            guard case .block(let block, _, _) = row.content,
                case .turnEnd(let turn) = block.content,
                let cost = conversation.cost(of: turn).map(Words.cost), costs[row.id] != cost
            else { continue }
            costs[row.id] = cost
            again(at)
        }
    }

    /// Bring the buttons of the turn that failed up to date.
    func failedChanged() {
        let old = failed
        guard conversation.failed != old else { return }
        failed = conversation.failed
        for id in Set([old?.id, failed?.id].compactMap(\.self)) {
            if let at = shown.firstIndex(where: { !$0.id.isFold && $0.id.order == id }) {
                again(at)
            }
        }
    }

    private func schedule() {
        guard !isScheduled else { return }
        isScheduled = true
        // A long reply takes longer to lay out than a frame, and must leave room for the rest.
        let pause = max(.milliseconds(8), min(lastTook * 5, .milliseconds(250)))
        let wait = max(.zero, pause - (.now - lastAt))
        DispatchQueue.main.asyncAfter(
            deadline: .now() + .microseconds(Int(wait / .microseconds(1)))
        ) { [weak self] in
            self?.isScheduled = false
            self?.sync()
        }
    }

    /// Show what the transcript has now.
    private func sync() {
        guard width > 0, !isMeasuring else { return }
        let began = ContinuousClock.now
        let rows = conversation.transcript.rows
        guard let change = Transcript.change(from: shown, to: rows) else { return }
        let changed =
            switch change {
            case .row(let at): at..<(at + 1)
            case .replaced(let at, _, let added): at..<(at + added)
            case .all: rows.indices
            }
        let unknown = changed.filter { !isMeasured(rows[$0]) }
        if unknown.count > 8 {
            measure(unknown.map { rows[$0] }) { [weak self] in
                guard let self else { return }
                sync()
                // The window can have got another width meanwhile, for the rows above too.
                if !isMeasuring, shown.contains(where: { !self.isMeasured($0) }) { remeasure() }
            }
            return
        }
        for at in unknown { layout(of: rows[at]) }
        apply(change, rows)
        lastTook = .now - began
        lastAt = .now
    }

    private func apply(_ change: RowsChange, _ rows: [Row]) {
        let before = shown.count
        var changes: String?
        if case .row(let at) = change, let old = shown[at].line, let new = rows[at].line,
            !new.hasPrefix(old)
        {
            changes = new
        }
        keepingPlace(onlyUp: true) {
            shown = rows
            switch change {
            case .all: table.reloadData()
            case .row(let at):
                if changes != nil { fade(at, isNew: false) }
                redraw(at)
                table.noteHeightOfRows(withIndexesChanged: [at])
            case .replaced(let at, let removed, let added):
                table.beginUpdates()
                table.removeRows(at: IndexSet(at..<(at + removed)), withAnimation: [])
                table.insertRows(at: IndexSet(at..<(at + added)), withAnimation: [])
                table.endUpdates()
                if !follows, at + removed >= before, added > removed {
                    reading.new += added - removed
                }
            }
        }
        if case .replaced(let at, _, let added) = change, added < 4 {
            for at in at..<(at + added) where comes(rows[at]) { fade(at, isNew: true) }
        }
        markSince()
        costsChanged()
        failedChanged()
        look()
    }

    /// Whether it is work that came just now, and not what a fold gave way to.
    private func comes(_ row: Row) -> Bool {
        guard case .block(let block, _, false) = row.content else { return false }
        return !row.id.isFold && block.folds
    }

    private func fade(_ at: Int, isNew: Bool) {
        guard let view = view(at) else { return }
        view.fades = fades
        view.fadeIn(isNew: isNew)
    }

    /// Lay the row `at` out again, because something beside it changed.
    private func again(_ at: Int) {
        extras[shown[at].id, default: 0] += 1
        let old = heights[shown[at].id]?.height
        layout(of: shown[at])
        redraw(at)
        if heights[shown[at].id]?.height != old {
            keepingPlace(onlyUp: true) { table.noteHeightOfRows(withIndexesChanged: [at]) }
        }
    }

    private func redraw(_ at: Int) {
        guard let view = view(at) else { return }
        view.row = shown[at].id
        view.fades = fades
        view.show(layout(of: shown[at]))
        view.selected = selected(at)
    }

    private func view(_ at: Int) -> RowView? {
        table.view(atColumn: 0, row: at, makeIfNecessary: false) as? RowView
    }

    // MARK: Measuring

    private func input(_ row: Row) -> RowInput {
        var input = RowInput(row: row, cost: costs[row.id])
        if !row.id.isFold, let failed, failed.id == row.id.order {
            input.remedies = failed.remedies
        }
        if row.id == sinceRow { input.since = since?.time }
        input.detail = conversation.transcript.detail.commands
        return input
    }

    private func isMeasured(_ row: Row) -> Bool {
        guard let known = heights[row.id] else { return false }
        return known.revision == row.revision && known.width == width
            && known.extra == extras[row.id, default: 0]
    }

    @discardableResult private func layout(of row: Row) -> RowLayout {
        let extra = extras[row.id, default: 0]
        let old = layouts[row.id]
        if let old, old.of.revision == row.revision, old.of.extra == extra, old.of.width == width {
            return old.layout
        }
        let layout = Composer(width: width).lay(input(row), after: old?.layout)
        let height = Height(
            revision: row.revision, extra: extra, width: width, height: layout.height)
        heights[row.id] = height
        layouts[row.id] = (height, layout)
        paint(layout, row.id)
        return layout
    }

    /// Measure `rows` away from the main thread, and keep the layouts of the last ones.
    private func measure(_ rows: [Row], then: @escaping @MainActor () -> Void) {
        isMeasuring = true
        let width = width
        let inputs = rows.map { (input($0), extras[$0.id, default: 0]) }
        measuring.async { [weak self] in
            let composer = Composer(width: width)
            // Text is drawn a piece at a time, so this shares the machine with what scrolls.
            var layouts: [RowLayout] = []
            var heights: [CGFloat] = []
            for (at, input) in inputs.enumerated() {
                autoreleasepool {
                    let layout = composer.lay(input.0)
                    heights.append(layout.height)
                    if at >= inputs.count - 30 { layouts.append(layout) }
                }
            }
            let made = (layouts, heights)
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                isMeasuring = false
                for (at, input) in inputs.enumerated() {
                    let row = input.0.row
                    let height = Height(
                        revision: row.revision, extra: input.1, width: width, height: made.1[at])
                    self.heights[row.id] = height
                    let kept = at - (inputs.count - made.0.count)
                    if kept >= 0, width == self.width {
                        self.layouts[row.id] = (height, made.0[kept])
                        paint(made.0[kept], row.id)
                    }
                }
                then()
            }
        }
    }

    private func paint(_ layout: RowLayout, _ id: Row.ID) {
        guard !layout.plain.isEmpty else { return }
        let plain = layout.plain
        Task { [weak self] in
            for code in plain { await Painter.shared.paint(code.text, code.language) }
            guard let self, let at = index(of: id), layouts[id]?.layout === layout else { return }
            again(at)
        }
    }

    /// Let go of the layouts that are far from what is in view.
    private func prune() {
        guard layouts.count > 160 else { return }
        let near = table.rows(in: table.visibleRect)
        let kept = max(near.location - 40, 0)..<(NSMaxRange(near) + 40)
        let ids = Set(kept.clamped(to: shown.indices).map { shown[$0].id })
        layouts = layouts.filter { ids.contains($0.key) }
    }

    // MARK: Width

    @objc private func resized() {
        // A scroller that always shows makes the clip view narrower, and moves no text.
        let new = min(max(scroll.frame.width - 2 * Look.margin, 200), Look.column)
        table.tableColumns.first?.width = scroll.contentView.bounds.width
        // AppKit takes the width of a scroller off twice when it comes with the rows.
        table.setFrameSize(
            NSSize(width: scroll.contentView.bounds.width, height: table.frame.height))
        makeRoom(top: scroll.contentInsets.top)
        guard new != width else {
            if follows { settle() }
            return
        }
        let isFirst = width == 0
        width = new
        guard !isFirst else { return sync() }
        remeasure()
    }

    /// The rows in view at once, and the others when there is time.
    private func remeasure() {
        let near = Range(table.rows(in: table.visibleRect)) ?? 0..<0
        for at in near.clamped(to: shown.indices) { redraw(at) }
        keepingPlace {
            table.noteHeightOfRows(withIndexesChanged: IndexSet(near.clamped(to: shown.indices)))
        }
        guard !isMeasuring else { return }
        let rest = shown.filter { !isMeasured($0) }
        guard !rest.isEmpty else { return }
        measure(rest) { [weak self] in
            guard let self else { return }
            // It was made wider or narrower meanwhile.
            if shown.contains(where: { !self.isMeasured($0) }) { return remeasure() }
            keepingPlace {
                table.noteHeightOfRows(withIndexesChanged: IndexSet(shown.indices))
            }
            sync()
        }
    }

    // MARK: Place

    private var clip: NSClipView { scroll.contentView }
    /// What of the conversation nothing covers.
    private var inView: CGRect {
        let insets = scroll.contentInsets
        var rect = clip.bounds
        rect.origin.y += insets.top
        rect.size.height = max(rect.height - insets.top - foot, 0)
        return rect
    }

    /// Where the end of the conversation is right above the field.
    var end: CGFloat {
        max(table.rowsEnd + foot - clip.bounds.height, -scroll.contentInsets.top)
    }

    /// As far as it scrolls.
    var furthest: CGFloat {
        max(table.rowsEnd - Reader.least - scroll.contentInsets.top, end)
    }

    /// Go to the end, but not back up to it from `y` further down.
    private func toEnd(from y: CGFloat? = nil) {
        let to = min(max(y ?? end, end), furthest)
        // What came has filled the room.
        if to <= end + 1 { isPast = false }
        move(to: to)
    }

    /// Something else has another height.
    private func settle() { toEnd(from: isPast ? clip.bounds.minY : nil) }

    private func move(to y: CGFloat) {
        guard abs(clip.bounds.minY - y) > 0.1 else { return }
        moving {
            clip.scroll(to: CGPoint(x: 0, y: y))
            scroll.reflectScrolledClipView(clip)
        }
    }

    /// Do what can move the clip view without the owner.
    private func moving(_ change: () -> Void) {
        let was = isMoving
        isMoving = true
        change()
        isMoving = was
    }

    /// Change the rows without moving what the owner reads.
    ///
    /// At the end they move up with what comes. With `onlyUp` they stay there when something
    /// folds, and do not fall back down.
    private func keepingPlace(onlyUp: Bool = false, _ change: () -> Void) {
        moving { keepPlace(onlyUp, change) }
    }

    private func keepPlace(_ onlyUp: Bool, _ change: () -> Void) {
        let first = table.row(at: CGPoint(x: 1, y: max(inView.minY, 0)))
        // What is being selected stays under the pointer.
        let isSelecting = dragging != nil
        let isHeld = !follows || isPast || onlyUp || isSelecting
        let anchor =
            !isHeld || !shown.indices.contains(first)
            ? nil : (shown[first].id, table.rect(ofRow: first).minY - clip.bounds.minY)
        let height = anchor == nil ? 0 : table.rect(ofRow: first).height
        NSAnimationContext.runAnimationGroup { context in
            context.duration = 0
            context.allowsImplicitAnimation = false
            change()
        }
        // The table can move once more when it has made the rows that came into view.
        for _ in 0..<3 {
            table.layoutSubtreeIfNeeded()
            if follows, !isSelecting {
                // A row that got lower itself would leave little in view.
                if let (id, away) = anchor, let at = index(of: id),
                    isPast || table.rect(ofRow: at).height >= height
                {
                    toEnd(from: table.rect(ofRow: at).minY - away)
                } else {
                    toEnd()
                }
            } else if let (id, away) = anchor, let at = index(of: id, orAfter: true) {
                // Less is left below it when the rows got lower.
                move(to: min(table.rect(ofRow: at).minY - away, furthest))
            }
        }
    }

    @objc private func scrolled() {
        // The clip view also moves when it or the scroll view gets another size, and there is
        // nothing to leave while the list is empty.
        let isSame = clip.bounds.size == size
        size = clip.bounds.size
        if !isMoving, !scroll.isSizing, isSame, !shown.isEmpty {
            let left = table.rowsEnd - inView.maxY
            follows = left < 24
            isPast = left < -1 && clip.bounds.minY > end + 1
            if follows { reading.new = 0 }
            scroller.wake()
        }
        look()
        prune()
        updateUnder()
    }

    /// Say whether the end is out of view, and ask for older blocks in time.
    private func look() {
        guard !shown.isEmpty else { return }
        if reading.isAway == follows { reading.isAway = !follows }
        let first = table.row(at: CGPoint(x: 1, y: max(inView.minY, 0)))
        guard first >= 0 else { return }
        if first < 12, !isMeasuring { conversation.loadOlder() }
    }

    func goToEnd() {
        isPast = false
        follow()
    }

    func follow() {
        follows = true
        reading.new = 0
        settle()
        look()
    }

    private func index(of id: Row.ID, orAfter: Bool = false) -> Int? {
        func isBefore(_ one: Row.ID, _ other: Row.ID) -> Bool {
            one.order == other.order ? one.isFold && !other.isFold : one.order < other.order
        }
        var low = 0
        var high = shown.count
        while low < high {
            let middle = (low + high) / 2
            if isBefore(shown[middle].id, id) { low = middle + 1 } else { high = middle }
        }
        guard low < shown.count else { return nil }
        return orAfter || shown[low].id == id ? low : nil
    }

    // MARK: Selecting

    /// The selection from its first to its last place.
    private var span: (first: (row: Int, offset: Int), last: (row: Int, offset: Int))? {
        guard let from, let to, from != to, let a = index(of: from.row), let b = index(of: to.row)
        else { return nil }
        let one = (row: a, offset: from.offset)
        let other = (row: b, offset: to.offset)
        return (a, from.offset) <= (b, to.offset) ? (one, other) : (other, one)
    }

    private func selected(_ at: Int) -> NSRange {
        guard let span, (span.first.row...span.last.row).contains(at) else {
            return NSRange(location: 0, length: 0)
        }
        let start = at == span.first.row ? span.first.offset : 0
        let end = at == span.last.row ? span.last.offset : 1 << 40
        return NSRange(location: start, length: max(end - start, 0))
    }

    private func showSelection() {
        guard let near = Range(table.rows(in: table.visibleRect)) else { return }
        for at in near.clamped(to: shown.indices) { view(at)?.selected = selected(at) }
    }

    var hasSelection: Bool { span != nil }

    func selectAll() {
        guard let first = shown.first, let last = shown.last else { return }
        from = Point(row: first.id, offset: 0)
        to = Point(row: last.id, offset: layout(of: last).length)
        showSelection()
    }

    func selectNothing() {
        from = nil
        to = nil
        showSelection()
    }

    func copy(asMarkdown: Bool = false) {
        if let text = selection(asMarkdown: asMarkdown) { put(text) }
    }

    /// What is selected, or whole blocks as they were written.
    func selection(asMarkdown: Bool = false) -> String? {
        guard let span else { return nil }
        var parts: [String] = []
        for at in span.first.row...span.last.row {
            if asMarkdown, case .block(let block, _, _) = shown[at].content {
                switch block.content {
                case .reply(let it): parts.append(it.markdown)
                case .thought(let it): parts.append(it.markdown)
                case .user(let it): parts.append(it.message)
                default: parts.append(block.text)
                }
                continue
            }
            let layout =
                layouts[shown[at].id]?.layout ?? Composer(width: width).lay(input(shown[at]))
            let all = NSRange(location: 0, length: layout.length)
            parts.append(layout.text(in: NSIntersectionRange(selected(at), all)))
        }
        return parts.filter { !$0.isEmpty }.joined(separator: "\n\n")
    }

    private func put(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    private func press(_ press: RowLayout.Press, at row: Int) {
        switch press {
        case .toggle:
            guard shown.indices.contains(row) else { return }
            let id = shown[row].id
            guard let now = conversation.transcript.rows.firstIndex(where: { $0.id == id }) else {
                return
            }
            // What was opened stays where it is.
            follows = false
            isPast = false
            conversation.transcript.toggle(now)
            sync()
            scrolled()
        case .copy(let text):
            put(text)
            view(row)?.shows(copied: text)
        case .remedy(let remedy): conversation.take(remedy)
        }
    }

    // MARK: Pointer

    /// The row, its view, and the place in it.
    private func hit(_ event: NSEvent) -> (row: Int, view: RowView, at: CGPoint)? {
        let point = table.convert(event.locationInWindow, from: nil)
        let row = table.row(at: CGPoint(x: 1, y: point.y))
        guard row >= 0, let view = view(row) else { return nil }
        return (row, view, view.convert(event.locationInWindow, from: nil))
    }

    private func point(_ event: NSEvent) -> Point? {
        guard !shown.isEmpty else { return nil }
        guard let (row, view, at) = hit(event), let layout = view.laid else {
            let isAbove = table.convert(event.locationInWindow, from: nil).y < 0
            let end = isAbove ? 0 : shown.count - 1
            return Point(
                row: shown[end].id, offset: isAbove ? 0 : self.layout(of: shown[end]).length)
        }
        return Point(row: shown[row].id, offset: layout.offset(at: view.place(at)))
    }

    func mouseDown(_ event: NSEvent) {
        down = event.locationInWindow
        pressed = nil
        link = nil
        if let (row, view, at) = hit(event), let button = view.button(at: at) {
            pressed = (row, button)
            // A click on the line opens it, and a drag selects its words.
            if case .copy = button.press { return }
        } else if let (_, view, at) = hit(event) {
            link = view.link(at: at)
        }
        guard let point = point(event) else { return }
        unit = min(event.clickCount, 3)
        if event.modifierFlags.contains(.shift), from != nil {
            to = point
        } else {
            let around = around(point)
            (from, to) = around
            firstUnit = around
        }
        showSelection()
    }

    /// The word or the paragraph at `point`, by how often was clicked.
    private func around(_ point: Point) -> (Point, Point) {
        guard unit > 1, let at = index(of: point.row) else { return (point, point) }
        let range = layout(of: shown[at]).part(around: point.offset, isParagraph: unit > 2)
        return (
            Point(row: point.row, offset: range.location),
            Point(row: point.row, offset: NSMaxRange(range))
        )
    }

    func mouseDragged(_ event: NSEvent) {
        if let pressed, case .copy = pressed.button.press { return }
        guard dragging == nil else {
            dragging?.event = event
            return drag(event)
        }
        // A hand that shakes a little still clicks.
        let to = event.locationInWindow
        guard hypot(to.x - down.x, to.y - down.y) >= 3 else { return }
        drag(event)
        // It goes on while the pointer rests past the edge.
        let timer = Timer(timeInterval: 1 / 60, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, let event = self.dragging?.event, self.goesOn(event) else {
                    return
                }
                self.drag(event)
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        dragging = (timer, event)
    }

    /// Scroll while the pointer is past an edge of what is in view, faster further away.
    ///
    /// AppKit's own way takes the room past the end for being out of view, which is most of what
    /// is seen, and scrolls to the end at once.
    private func goesOn(_ event: NSEvent) -> Bool {
        let y = clip.convert(event.locationInWindow, from: nil).y
        let view = inView
        let past = y < view.minY ? y - view.minY : max(y - view.maxY, 0)
        guard past != 0 else { return false }
        let now = clip.bounds.minY
        let step = min(max(past * 0.2, -24), 24)
        let to = min(max(now + step, -scroll.contentInsets.top), max(end, now))
        guard abs(to - now) > 0.1 else { return false }
        clip.scroll(to: CGPoint(x: 0, y: to))
        scroll.reflectScrolledClipView(clip)
        return true
    }

    private func drag(_ event: NSEvent) {
        guard let point = point(event), let (first, last) = firstUnit else { return }
        let (start, end) = around(point)
        func isBefore(_ one: Point, _ other: Point) -> Bool {
            guard let a = index(of: one.row), let b = index(of: other.row) else { return false }
            return (a, one.offset) < (b, other.offset)
        }
        if isBefore(start, first) { (from, to) = (last, start) } else { (from, to) = (first, end) }
        showSelection()
    }

    func mouseUp(_ event: NSEvent) {
        if let timer = dragging?.timer {
            timer.invalidate()
            dragging = nil
            // Much came while the owner selected, so what they selected stays in view.
            if follows, table.rowsEnd - inView.maxY >= 24 {
                follows = false
                look()
            }
        }
        defer { (pressed, link) = (nil, nil) }
        guard event.clickCount <= 1, !hasSelection || pressed?.button.press != .toggle else {
            return
        }
        if let pressed, let (row, view, at) = hit(event), row == pressed.row,
            view.button(at: at)?.press == pressed.button.press
        {
            press(pressed.button.press, at: row)
        } else if let link, !hasSelection, let (_, view, at) = hit(event), view.link(at: at) == link
        {
            NSWorkspace.shared.open(link)
        }
    }

    func mouseMoved(_ event: NSEvent) {
        // What floats over the conversation has a pointer of its own.
        guard isOnTop(at: event.locationInWindow) else { return change(under: nil) }
        let hit = hit(event)
        change(under: hit?.view, hit?.at)
        guard let hit else { return point(as: .arrow) }
        point(as: hit.view.pointer(at: hit.at))
        // It says where a link leads before a click goes there.
        let tip = hit.view.link(at: hit.at)?.absoluteString ?? hit.view.button(at: hit.at)?.name
        let isLine = hit.view.button(at: hit.at)?.press == .toggle
        // Setting it again makes AppKit look for the pointer's place again.
        let new = isLine ? nil : tip
        if table.toolTip != new { table.toolTip = new }
    }

    /// SwiftUI sets the pointer of the whole window, so it has to know. It is a moment later.
    private func point(as pointer: Pointer) {
        if reading.pointer != pointer { reading.pointer = pointer }
        pointer.cursor.set()
    }

    func mouseLeft() {
        change(under: nil)
        if reading.pointer != .arrow { reading.pointer = .arrow }
    }

    /// Whether nothing covers the conversation at this place in the window.
    private func isOnTop(at point: CGPoint) -> Bool {
        guard let frame = table.window?.contentView?.superview else { return true }
        return frame.hitTest(point)?.isDescendant(of: scroll) ?? false
    }

    private func change(under view: RowView?, _ at: CGPoint? = nil) {
        if view !== under {
            under?.isUnderPointer = false
            under?.over = nil
            view?.isUnderPointer = true
            under = view
        }
        view?.over = at.flatMap { view?.button(at: $0)?.rect }
    }

    /// The pointer rests, and the rows move under it.
    private func updateUnder() {
        guard let window = table.window, window.isKeyWindow else { return }
        let place = window.mouseLocationOutsideOfEventStream
        let point = table.convert(place, from: nil)
        guard dragging == nil, isOnTop(at: place) else {
            return change(under: nil)
        }
        let row = table.row(at: CGPoint(x: 1, y: point.y))
        guard row >= 0, let view = view(row) else { return change(under: nil) }
        let at = view.convert(place, from: nil)
        change(under: view, at)
        self.point(as: view.pointer(at: at))
    }

    func menu() -> NSMenu {
        let menu = NSMenu()
        let entries: [(String, String, Selector, Bool)] = [
            ("Copy", "square.on.square", #selector(ReaderTable.copy(_:)), hasSelection),
            (
                "Copy as Markdown", "text.quote", #selector(ReaderTable.copyAsMarkdown(_:)),
                hasSelection
            ),
            ("Select All", "selection.pin.in.out", #selector(ReaderTable.selectAll(_:)), true),
        ]
        menu.autoenablesItems = false
        for (name, icon, action, isEnabled) in entries {
            let item = NSMenuItem(title: name, action: action, keyEquivalent: "")
            item.image = NSImage(systemSymbolName: icon, accessibilityDescription: nil)
            item.target = table
            item.isEnabled = isEnabled
            menu.addItem(item)
        }
        return menu
    }
}

extension Reader: TranscriptWatcher {
    func rowsChanged(_ change: RowsChange) {
        if change == .all, width > 0, !isMeasuring { sync() } else { schedule() }
    }
}

extension Reader: NSTableViewDataSource, NSTableViewDelegate {
    func numberOfRows(in tableView: NSTableView) -> Int { shown.count }

    func tableView(_ tableView: NSTableView, heightOfRow row: Int) -> CGFloat {
        guard shown.indices.contains(row) else { return 1 }
        return max(heights[shown[row].id]?.height ?? layout(of: shown[row]).height, 1)
    }

    func tableView(_ tableView: NSTableView, viewFor column: NSTableColumn?, row: Int) -> NSView? {
        let view =
            tableView.makeView(withIdentifier: RowView.name, owner: nil) as? RowView ?? RowView()
        view.identifier = RowView.name
        view.isUnderPointer = false
        view.row = shown[row].id
        view.fades = fades
        view.show(layout(of: shown[row]))
        view.selected = selected(row)
        let id = shown[row].id
        view.press = { [weak self] press in
            guard let self, let at = index(of: id) else { return }
            self.press(press, at: at)
        }
        return view
    }

    func tableView(_ tableView: NSTableView, shouldSelectRow row: Int) -> Bool { false }
}

final class ReaderTable: NSTableView {
    weak var reader: Reader?

    /// Where the last row ends. The table itself is never lower than what it scrolls in.
    var rowsEnd: CGFloat { numberOfRows > 0 ? rect(ofRow: numberOfRows - 1).maxY : 0 }

    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { false }

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        if event.modifierFlags.contains(.control) { return super.mouseDown(with: event) }
        reader?.mouseDown(event)
    }

    override func mouseDragged(with event: NSEvent) { reader?.mouseDragged(event) }
    override func mouseUp(with event: NSEvent) { reader?.mouseUp(event) }
    override func menu(for event: NSEvent) -> NSMenu? { reader?.menu() }

    // The areas that send these are of the scroll view.
    override func mouseMoved(with event: NSEvent) { reader?.mouseMoved(event) }
    override func mouseExited(with event: NSEvent) { reader?.mouseLeft() }
    override func cursorUpdate(with event: NSEvent) { reader?.mouseMoved(event) }

    override func keyDown(with event: NSEvent) {
        let isPlain = event.modifierFlags.isDisjoint(with: [.command, .control])
        let first = event.charactersIgnoringModifiers?.unicodeScalars.first
        // The arrows, `Page Down`, and their like are in the private area.
        let isText =
            first.map { $0.value >= 0x20 && $0.value != 0x7f && $0.value < 0xf700 } ?? false
        if isPlain, isText, let types = reader?.types { return types(event) }
        switch first?.value {
        case UInt32(NSHomeFunctionKey): scrollToBeginningOfDocument(nil)
        case UInt32(NSEndFunctionKey): scrollToEndOfDocument(nil)
        case UInt32(NSUpArrowFunctionKey): enclosingScrollView?.lineUp(40)
        case UInt32(NSDownArrowFunctionKey): enclosingScrollView?.lineUp(-40)
        case UInt32(NSPageUpFunctionKey): enclosingScrollView?.pageUp(nil)
        case UInt32(NSPageDownFunctionKey): enclosingScrollView?.pageDown(nil)
        default: super.keyDown(with: event)
        }
    }

    override func scrollToEndOfDocument(_ sender: Any?) { reader?.goToEnd() }

    @objc func copy(_ sender: Any?) { reader?.copy() }
    @objc func copyAsMarkdown(_ sender: Any?) { reader?.copy(asMarkdown: true) }
    override func selectAll(_ sender: Any?) { reader?.selectAll() }

    override func validateUserInterfaceItem(_ item: any NSValidatedUserInterfaceItem) -> Bool {
        if item.action == #selector(copy(_:)) { return reader?.hasSelection == true }
        if item.action == #selector(selectAll(_:)) { return true }
        return super.validateUserInterfaceItem(item)
    }
}

/// What the conversation scrolls in.
final class ReaderScroll: NSScrollView {
    /// What floats over the conversation at its bottom takes this much.
    var foot: CGFloat = 0
    /// Whether it moves what is in view because it gets another size.
    private(set) var isSizing = false

    override func setFrameSize(_ size: NSSize) {
        isSizing = true
        super.setFrameSize(size)
        isSizing = false
    }

    private var area: NSTrackingArea?

    /// The pointer is followed here, since the insets of the table take most of it away.
    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        guard area == nil, let table = documentView else { return }
        let new = NSTrackingArea(
            rect: .zero,
            options: [
                .mouseMoved, .mouseEnteredAndExited, .cursorUpdate, .activeInKeyWindow,
                .inVisibleRect,
            ], owner: table)
        addTrackingArea(new)
        area = new
    }

    /// The other style draws the scroller in a layer of its own that is too narrow for the knob.
    override var scrollerStyle: NSScroller.Style {
        get { .legacy }
        set { super.scrollerStyle = .legacy }
    }

    /// AppKit keeps clicks in the insets from the rows. The room below the end is such an inset,
    /// and it lies over most of what is in view.
    override func hitTest(_ point: NSPoint) -> NSView? {
        let hit = super.hitTest(point)
        guard hit === self else { return hit }
        let place = convert(point, from: superview)
        guard place.y >= contentInsets.top, place.y < bounds.height - foot else { return hit }
        return documentView?.hitTest(contentView.convert(place, from: self)) ?? hit
    }
}

extension NSScrollView {
    fileprivate func lineUp(_ by: CGFloat) {
        let y = contentView.bounds.minY - by
        let end =
            ((documentView as? ReaderTable)?.rowsEnd ?? 0) + contentInsets.bottom
            - contentView.bounds.height
        contentView.scroll(
            to: CGPoint(x: 0, y: min(max(y, -contentInsets.top), max(end, -contentInsets.top))))
        reflectScrolledClipView(contentView)
    }
}

/// The conversation in SwiftUI.
struct ReaderView: NSViewRepresentable {
    let conversation: Conversation
    let reading: Reading
    var top: CGFloat
    var bottom: CGFloat
    /// Read so that a cost that came is drawn.
    var spending: Servo.SpendingTotals?
    /// Read for its buttons.
    var failed: Failed?
    var types: (NSEvent) -> Void

    func makeCoordinator() -> Reader { Reader(conversation, reading) }

    func makeNSView(context: Context) -> NSScrollView {
        let reader = context.coordinator
        reader.types = types
        reader.set(top: top, bottom: bottom)
        return reader.scroll
    }

    func updateNSView(_ view: NSScrollView, context: Context) {
        let reader = context.coordinator
        reader.types = types
        reader.set(top: top, bottom: bottom)
        // Telling SwiftUI of a change while it updates would be another update.
        Task {
            reader.costsChanged()
            reader.failedChanged()
        }
    }

    static func dismantleNSView(_ view: NSScrollView, coordinator: Reader) { coordinator.leave() }
}

/// SwiftUI draws the pointer over the conversation, so that it does not set another one.
struct ReaderPointer: ViewModifier {
    let reading: Reading

    func body(content: Content) -> some View { content.pointerStyle(reading.pointer.style) }
}
