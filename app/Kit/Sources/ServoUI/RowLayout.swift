import AppKit
import ServoKit
import ServoProtocol

/// What a row is made from.
nonisolated struct RowInput: Sendable {
    var row: Row
    /// What the turn cost that it ends.
    var cost: String?
    /// What can be done about the failure that it shows.
    var remedies: [Failed.Remedy] = []
    /// When the owner left, if this is the first row that came since.
    var since: String?
    /// How much of a command shows by itself.
    var detail = Servo.CommandLevel.command
}

/// Everything in a row, with its place.
nonisolated final class RowLayout: @unchecked Sendable {
    struct Piece {
        var box: TextBox
        var origin: CGPoint
        /// What a copy has before it, such as the marker of a list item.
        var lead = ""
        /// What a copy has between it and the piece before.
        var gap = "\n\n"
        /// Where its text starts in the text of the row.
        var start = 0
        var isCode = false
    }

    enum Shape {
        case ground(CGRect, radius: CGFloat, NSColor)
        /// A line around it.
        case frame(CGRect, radius: CGFloat, NSColor)
        /// A ground whose lower corners are square.
        case top(CGRect, radius: CGFloat, NSColor)
        case icon(String, CGRect, NSColor)
        case work(Words.Kind, CGRect, NSColor)

        fileprivate func moved(by y: CGFloat) -> Shape {
            func moved(_ rect: CGRect) -> CGRect { rect.offsetBy(dx: 0, dy: y) }
            return switch self {
            case .ground(let rect, let radius, let color):
                .ground(moved(rect), radius: radius, color)
            case .frame(let rect, let radius, let color):
                .frame(moved(rect), radius: radius, color)
            case .top(let rect, let radius, let color):
                .top(moved(rect), radius: radius, color)
            case .icon(let name, let rect, let color): .icon(name, moved(rect), color)
            case .work(let kind, let rect, let color): .work(kind, moved(rect), color)
            }
        }
    }

    /// The last of the row is higher than its room, in which it scrolls.
    struct Pane {
        var rect: CGRect
        /// How high what is in it is.
        var content: CGFloat
        var offset: CGFloat
        /// Where what is in it begins.
        var pieces: Int
        var shapes: Int
        var marks: Int
        var buttons: Int

        var most: CGFloat { content - rect.height }
    }

    enum Press: Equatable {
        case toggle
        case copy(String)
        case remedy(Failed.Remedy)
    }

    struct Button {
        var rect: CGRect
        var press: Press
        var name: String
        /// Whether it is there only under the pointer.
        var isHidden = false
    }

    var pieces: [Piece] = []
    var shapes: [Shape] = []
    var buttons: [Button] = []
    var spinner: CGRect?
    /// A time that counts, with its right end at the top right of the rectangle.
    var clock: (since: Date, rect: CGRect)?
    /// A time that shows under the pointer.
    var took: (String, CGRect)?
    var height: CGFloat = 0
    /// Code that has no colors yet.
    var plain: [(text: String, language: String)] = []
    /// The slabs that the pieces were made from, for the next one of the same row.
    var slabs: [(slab: Slab, boxes: [TextBox])] = []
    /// Whether the last of them was still growing.
    var grows = false
    /// Whether it is a reply whose text still comes.
    var arrives = false
    /// The code in it, with the colors it has so far.
    var codes: [NSAttributedString] = []
    /// Text that is not selected with the rest, such as the markers of a list.
    var marks: [(box: TextBox, origin: CGPoint)] = []
    var width: CGFloat = 0

    var pane: Pane?

    var length: Int { pieces.last.map { $0.start + $0.box.length } ?? 0 }

    fileprivate func add(_ piece: Piece) {
        var piece = piece
        piece.start = length
        pieces.append(piece)
    }

    // MARK: Pane

    /// Scroll what is in the pane. Returns whether it moved.
    @discardableResult func scroll(by distance: CGFloat) -> Bool {
        guard var pane else { return false }
        let to = min(max(pane.offset + distance, 0), pane.most)
        let by = pane.offset - to
        guard by != 0 else { return false }
        pane.offset = to
        self.pane = pane
        for at in pane.pieces..<pieces.count { pieces[at].origin.y += by }
        for at in pane.shapes..<shapes.count { shapes[at] = shapes[at].moved(by: by) }
        for at in pane.marks..<marks.count { marks[at].origin.y += by }
        for at in pane.buttons..<buttons.count { buttons[at].rect.origin.y += by }
        return true
    }

    /// Whether what the pane has from `first` on is seen at `point`, if `at` is of it.
    private func isSeen(_ at: Int, from first: Int?, _ point: CGPoint) -> Bool {
        guard let pane, let first else { return true }
        return at >= first ? pane.rect.contains(point) : !pane.rect.contains(point)
    }

    func button(at point: CGPoint) -> Button? {
        buttons.indices.first {
            buttons[$0].rect.contains(point) && isSeen($0, from: pane?.buttons, point)
        }.map { buttons[$0] }
    }

    // MARK: Text

    /// The text of `range`, as a copy has it.
    func text(in range: NSRange) -> String {
        var out = ""
        for piece in pieces {
            let own = NSRange(location: piece.start, length: piece.box.length)
            let part = NSIntersectionRange(own, range)
            let isWhole = range.location <= own.location && NSMaxRange(range) >= NSMaxRange(own)
            guard part.length > 0 || (isWhole && own.length == 0) else { continue }
            if !out.isEmpty { out += piece.gap }
            if part.location == own.location { out += piece.lead }
            let inside = NSRange(location: part.location - own.location, length: part.length)
            out += (piece.box.string as NSString).substring(with: inside)
        }
        return out
    }

    /// The place in the row's text that is nearest to `point`.
    func offset(at point: CGPoint) -> Int {
        guard var best = pieces.first else { return 0 }
        var distance = CGFloat.infinity
        for (index, piece) in pieces.enumerated() {
            var rect = CGRect(origin: piece.origin, size: piece.box.size)
            if let pane, index >= pane.pieces {
                rect = rect.intersection(pane.rect)
                if rect.isNull { continue }
            }
            let down = max(rect.minY - point.y, point.y - rect.maxY, 0)
            let across = max(rect.minX - point.x, point.x - rect.maxX, 0)
            // What is on the same line is nearer than what is above.
            let far = down * 1000 + across
            if far < distance { (best, distance) = (piece, far) }
        }
        let local = CGPoint(x: point.x - best.origin.x, y: point.y - best.origin.y)
        return best.start + (best.box.offset(at: local, nearest: true) ?? 0)
    }

    func link(at point: CGPoint) -> String? {
        for (index, piece) in pieces.enumerated() where isSeen(index, from: pane?.pieces, point) {
            let local = CGPoint(x: point.x - piece.origin.x, y: point.y - piece.origin.y)
            guard local.y >= 0, local.y < piece.box.size.height, local.x >= 0,
                local.x <= piece.box.size.width
            else { continue }
            if let link = piece.box.link(at: local) { return link }
        }
        return nil
    }

    /// Whether `point` is on the text, or between two parts of it, where a drag selects too.
    func isText(at point: CGPoint) -> Bool {
        let rects = pieces.map { CGRect(origin: $0.origin, size: $0.box.size) }
        guard let first = rects.first else { return false }
        return rects.dropFirst().reduce(first) { $0.union($1) }.insetBy(dx: -8, dy: -4)
            .contains(point)
    }

    /// The word, or the paragraph, around `offset`.
    func part(around offset: Int, isParagraph: Bool) -> NSRange {
        guard let piece = pieces.last(where: { $0.start <= offset }), piece.box.length > 0 else {
            return NSRange(location: offset, length: 0)
        }
        let at = min(offset - piece.start, piece.box.length - 1)
        let own =
            isParagraph
            ? (piece.box.string as NSString).paragraphRange(for: NSRange(location: at, length: 0))
            : piece.box.text.doubleClick(at: at)
        return NSRange(location: piece.start + own.location, length: own.length)
    }
}

/// Lays rows out. It is safe on any thread.
nonisolated struct Composer {
    /// How wide the conversation is, without its margins.
    var width: CGFloat

    /// `old` is the layout that the same row had, whose text is used again where it stayed.
    func lay(_ input: RowInput, after old: RowLayout? = nil) -> RowLayout {
        let layout = RowLayout()
        layout.width = width
        var pen = Pen(layout: layout, width: width, old: old?.width == width ? old : nil)
        pen.before = old?.pane
        pen.detail = input.detail
        if let since = input.since { pen.since(since) }
        switch input.row.content {
        case .fold(let fold):
            pen.y += 5
            pen.line(fold.parts, or: fold.line, isOpen: fold.isOpen, took: fold.tookMs)
            pen.y += 5
        case .block(let block, let isOpen, let isInside):
            let isWork = isInside || input.row.id.isFold
            pen.y += isWork ? 5 : 11
            if isInside { pen.x = 18 }
            pen.thought = input.row.line
            // The line of a single command stands for finished work, as that of more does.
            pen.isFold = input.row.id.isFold
            pen.draw(block, isOpen: isOpen, cost: input.cost, remedies: input.remedies)
            pen.y += isWork ? 5 : 11
        }
        layout.height = pen.y.rounded(.up)
        return layout
    }

    private struct Pen {
        let layout: RowLayout
        /// Where the right edge is.
        var width: CGFloat
        var old: RowLayout?
        var x: CGFloat = 0
        var y: CGFloat = 0
        /// The shapes beside the quotes that the last slab is in.
        var bars: [Int] = []
        /// Whether text is still added to its end.
        var grows = false
        /// What a thought that goes on is at.
        var thought: String?
        var isFold = false
        var detail = Servo.CommandLevel.command
        /// The pane that the row had before.
        var before: RowLayout.Pane?
        var left: CGFloat { width - x }

        // MARK: Blocks

        mutating func draw(
            _ block: Servo.Block, isOpen: Bool, cost: String?, remedies: [Failed.Remedy]
        ) {
            let isLive = block.state == .live
            grows = isLive
            let since = isLive ? block.at.flatMap(Sidebar.date) : nil
            switch block.content {
            case .user(let it): message(it.message, files: it.attachments.map(\.name))
            case .outside(let it):
                note(block.text, "arrow.down.message", Look.dim)
                if isOpen { markdown(it.message, dim: true) }
            case .reply(let it):
                layout.arrives = isLive
                markdown(it.markdown)
                if let cut = it.cut, !isLive {
                    if !it.markdown.isEmpty { y += 8 }
                    note(cut == "interrupted" ? "Stopped here" : "Cut short: \(cut)", nil, Look.dim)
                }
                if !it.markdown.isEmpty {
                    if isLive {
                        // The room is there from the start, so nothing moves at the end.
                        y += Pen.controlRoom
                    } else {
                        controls(.copy(it.markdown), "Copy the reply", at: 0)
                    }
                }
            case .thought(let it):
                if isLive {
                    running("Thinking", since: since, then: isOpen ? nil : thought)
                    if block.opens {
                        let whole = CGRect(x: x, y: y - 20, width: left, height: 20)
                        layout.buttons.append(
                            .init(rect: whole, press: .toggle, name: isOpen ? "Close" : "Open"))
                    }
                } else {
                    line(
                        it.tookMs.map { "Thought for \(Words.took($0))" } ?? "Thought",
                        isOpen: block.opens ? isOpen : nil, took: nil, kind: .thought)
                }
                if isOpen, !it.markdown.isEmpty {
                    y += 6
                    // Under the words of its line.
                    let inset: CGFloat = isLive ? 24 : Pen.words
                    x += inset
                    pane(followsEnd: isLive) { $0.markdown(it.markdown, dim: true) }
                    x -= inset
                }
            case .command(let it), .shell(let it):
                command(
                    it, text: block.text, kind: block.kind, isLive: isLive, isOpen: isOpen,
                    since: since)
            case .agent(let it):
                if isLive, it.ended == nil {
                    running(block.text, since: since)
                } else {
                    line(
                        block.text, isOpen: block.opens ? isOpen : nil, took: it.tookMs,
                        kind: .agent)
                }
                if isOpen, !it.markdown.isEmpty {
                    y += 6
                    markdown(it.markdown)
                }
            case .hook(let it):
                line(block.text, isOpen: isOpen, took: nil, kind: .hook)
                if isOpen {
                    y += 6
                    paper(Seen.output(it.message))
                }
            case .turnEnd(let it): end(it, cost: cost)
            case .failure(let it):
                failure(block.text, it.hint, remedies)
            case .warning(let it):
                note(block.text, "exclamationmark.triangle", Look.need, color: Look.ink)
                if let hint = it.hint { under(hint) }
            case .skill, .question:
                line(block.text, isOpen: nil, took: nil, kind: block.kind)
            case .note, .permission, .sandbox, .grant, .unknown, .newer:
                note(block.text, nil, Look.dim)
            }
        }

        private mutating func message(_ text: String, files: [String?]) {
            let most = (width * 0.82).rounded() - 32
            let body = Look.attributes(Look.text(16), Look.ink, height: 24)
            let names = files.map { $0 ?? "Image" }.joined(separator: ", ")
            var boxes: [TextBox] = []
            if !names.isEmpty {
                let dim = Look.attributes(Look.text(13), Look.dim, height: 20)
                boxes.append(
                    TextBox(NSAttributedString(string: names, attributes: dim), width: most))
            }
            if !text.isEmpty {
                boxes.append(
                    TextBox(NSAttributedString(string: text, attributes: body), width: most))
            }
            let wide = (boxes.map(\.size.width).max() ?? 0) + 32
            let high = boxes.map(\.size.height).reduce(0, +) + 20
            let bubble = CGRect(x: width - wide, y: y, width: wide, height: high)
            layout.shapes.append(.ground(bubble, radius: 19, Look.message))
            var inside = y + 10
            for box in boxes {
                layout.add(.init(box: box, origin: CGPoint(x: bubble.minX + 16, y: inside)))
                inside += box.size.height
            }
            y += high
            controls(.copy(text), "Copy the message", at: width - 27)
        }

        /// What can be done with a message, below it. Its icon is in line with the text above.
        private mutating func controls(_ press: RowLayout.Press, _ name: String, at x: CGFloat) {
            layout.buttons.append(
                .init(
                    rect: CGRect(x: x - 5, y: y + 4, width: 22, height: 22), press: press,
                    name: name, isHidden: true))
            y += Pen.controlRoom
        }

        /// The rest of the height of the controls is in the room that is between rows anyway.
        private static let controlRoom: CGFloat = 16

        private mutating func command(
            _ it: Servo.CommandBlock, text: String, kind: Words.Kind?, isLive: Bool, isOpen: Bool,
            since: Date?
        ) {
            let name = it.description ?? text
            let command = Seen.spelled(it.command)
            let saysCommand = !isOpen && !isFold && detail != .description
            if isLive, it.ran != .job {
                running(name, since: since)
                if saysCommand { first(of: command, at: 24) }
            } else {
                line(
                    name, isOpen: isOpen, took: it.tookMs,
                    bad: it.ran == .failed || it.ran == .refused, kind: kind)
                if saysCommand { first(of: command, at: Pen.words) }
            }
            guard isOpen else { return }
            y += 6
            var said = ""
            if let output = it.output {
                if output.binary {
                    said = "It printed data that is not text"
                } else {
                    if let start = output.start { said = Seen.output(start) + "\n\n…\n\n" }
                    said += Seen.output(output.end)
                }
            }
            if let problem = it.problem {
                said += (said.isEmpty ? "" : "\n") + problem.message
            }
            if let code = it.exitCode, code != 0 {
                said += (said.isEmpty || said.hasSuffix("\n") ? "" : "\n") + "Exit code \(code)"
            }
            let output = said.trimmingCharacters(in: .newlines)
            // Nobody asked for this one, so it leaves room for the rest.
            guard detail == .output else { return paper(output, command: command) }
            pane(followsEnd: true) { $0.paper(output, command: command) }
        }

        /// The most of a thought that shows at once.
        private static let most: CGFloat = 240

        /// Draw what may be too high, and let it scroll in a pane of its own then.
        private mutating func pane(followsEnd: Bool, _ draw: (inout Pen) -> Void) {
            let top = y
            let first = (
                layout.pieces.count, layout.shapes.count, layout.marks.count, layout.buttons.count
            )
            draw(&self)
            // Not for a line or two.
            guard y - top > Pen.most + 40 else { return }
            layout.pane = .init(
                rect: CGRect(x: x, y: top, width: left, height: Pen.most), content: y - top,
                offset: 0, pieces: first.0, shapes: first.1, marks: first.2, buttons: first.3)
            y = top + Pen.most
            guard let before else {
                layout.scroll(by: followsEnd ? .infinity : 0)
                return
            }
            let wasAtEnd = before.offset >= before.most - 1
            layout.scroll(by: followsEnd && wasAtEnd ? .infinity : before.offset)
        }

        /// Fixed-width text on a ground of its own.
        private mutating func paper(_ said: String, command: String? = nil) {
            let ground = layout.shapes.count
            let top = y
            let room = left - 28
            y += 11
            if let command {
                let ink = Look.attributes(
                    Look.mono(12.5), Look.ink, height: 20, breaking: .byCharWrapping)
                let box = TextBox(
                    NSAttributedString(string: command, attributes: ink), width: room - 16)
                let mark = Look.attributes(Look.mono(12.5), Look.dim, height: 20)
                layout.add(
                    .init(
                        box: TextBox(NSAttributedString(string: "$", attributes: mark), width: 14),
                        origin: CGPoint(x: x + 14, y: y)))
                layout.add(
                    .init(box: box, origin: CGPoint(x: x + 30, y: y), gap: " ", isCode: true))
                y += box.size.height
            }
            if !said.isEmpty {
                if command != nil { y += 6 }
                let dim = Look.attributes(
                    Look.mono(12), Look.dim, height: 18, breaking: .byCharWrapping)
                let box = TextBox(NSAttributedString(string: said, attributes: dim), width: room)
                layout.add(
                    .init(box: box, origin: CGPoint(x: x + 14, y: y), gap: "\n", isCode: true))
                y += box.size.height
            }
            y += 11
            layout.shapes.insert(
                .ground(CGRect(x: x, y: top, width: left, height: y - top), radius: 12, Look.paper),
                at: ground)
        }

        private mutating func end(_ it: Servo.TurnEndBlock, cost: String?) {
            let (icon, color): (String, NSColor) =
                switch it.reason {
                case .completed: ("checkmark", Look.ok)
                case .interrupted, .stopped: ("stop.circle", Look.dim)
                case .error, .newer: ("xmark", Look.bad)
                }
            var words = Words.ended(it)
            if let stopped = it.stoppedBy { words += ": \(stopped.reason)" }
            if let cost { words += "   \(cost)" }
            note(words, icon, color)
            if let hint = it.stoppedBy?.hint { under(hint) }
        }

        // MARK: Lines

        /// Where the words of a line with an icon start.
        private static let words: CGFloat = 40

        /// The line of finished work, each part of it behind its icon.
        mutating func line(
            _ parts: [Words.Part], or text: String, isOpen: Bool, took: UInt64?
        ) {
            guard let first = parts.first, parts.count > 1 else {
                return line(text, isOpen: isOpen, took: took, kind: parts.first?.kind)
            }
            let dim = Look.attributes(Look.text(13), Look.dim, height: 20)
            let top = y
            var at = x + 18
            for part in parts {
                let box = TextBox(
                    NSAttributedString(string: part.text, attributes: dim), width: left - 100)
                if at > x + 18, at + 22 + box.size.width > width - 64 {
                    at = x + 18
                    y += 22
                }
                layout.shapes.append(
                    .work(part.kind, CGRect(x: at, y: y + 3, width: 14, height: 14), Look.dim))
                layout.add(
                    .init(
                        box: box, origin: CGPoint(x: at + 22, y: y),
                        gap: part == first ? "\n\n" : ", "))
                at += 22 + box.size.width.rounded(.up) + 16
            }
            y += 20
            opens(from: top, isOpen: isOpen, took: took)
        }

        /// The arrow, the time, and the button of the line that began at `top`.
        private mutating func opens(from top: CGFloat, isOpen: Bool?, took: UInt64?) {
            if let took {
                layout.took = (
                    Words.took(took), CGRect(x: width - 60, y: top, width: 60, height: 20)
                )
            }
            guard let isOpen else { return }
            layout.shapes.append(
                .icon(
                    isOpen ? "chevron.down" : "chevron.right",
                    CGRect(x: x, y: top + 5, width: 10, height: 10), Look.dim))
            layout.buttons.append(
                .init(
                    rect: CGRect(x: x, y: top, width: left, height: y - top), press: .toggle,
                    name: isOpen ? "Close" : "Open"))
        }

        /// A line that a click opens, when `isOpen` says how it stands.
        mutating func line(
            _ text: String, isOpen: Bool?, took: UInt64?, bad: Bool = false,
            kind: Words.Kind? = nil
        ) {
            let dim = Look.attributes(Look.text(13), Look.dim, height: 20)
            let start: CGFloat = isOpen == nil ? 0 : 18
            if bad {
                layout.shapes.append(
                    .icon(
                        "xmark", CGRect(x: x + start + 2, y: y + 5, width: 10, height: 10),
                        Look.bad))
            } else if let kind {
                layout.shapes.append(
                    .work(kind, CGRect(x: x + start, y: y + 3, width: 14, height: 14), Look.dim))
            }
            let inset = start + (bad || kind != nil ? 22 : 0)
            let box = TextBox(
                NSAttributedString(string: text, attributes: dim), width: left - inset - 60)
            layout.add(.init(box: box, origin: CGPoint(x: x + inset, y: y)))
            let top = y
            y += box.size.height
            opens(from: top, isOpen: isOpen, took: took)
        }

        /// The first line of `command`, below what it is for.
        private mutating func first(of command: String, at inset: CGFloat) {
            guard !command.isEmpty else { return }
            y += 3
            let dim = Look.attributes(
                Look.mono(12), Look.dim, height: 18, breaking: .byTruncatingTail)
            let first = command.prefix { $0 != "\n" }
            let box = TextBox(
                NSAttributedString(string: String(first), attributes: dim), width: left - inset)
            layout.add(.init(box: box, origin: CGPoint(x: x + inset, y: y), gap: "\n"))
            y += box.size.height
        }

        /// Where what is new begins.
        mutating func since(_ time: String) {
            let accent = Look.attributes(Look.text(12), Look.accent, height: 18)
            let box = TextBox(
                NSAttributedString(string: "New since \(time)", attributes: accent), width: width)
            let start = ((width - box.size.width) / 2).rounded()
            layout.marks.append((box, CGPoint(x: start, y: 10)))
            let line = Look.accent.withAlphaComponent(0.5)
            for (from, to) in [(0, start - 12), (start + box.size.width + 12, width)]
            where to > from {
                layout.shapes.append(
                    .ground(
                        CGRect(x: from, y: 19, width: to - from, height: 1), radius: 0, line))
            }
            y = 34
        }

        /// What goes on now.
        private mutating func running(_ text: String, since: Date?, then: String? = nil) {
            layout.spinner = CGRect(x: x, y: y + 3, width: 14, height: 14)
            let ink = Look.attributes(Look.text(14), Look.ink, height: 20)
            let box = TextBox(NSAttributedString(string: text, attributes: ink), width: left - 94)
            layout.add(.init(box: box, origin: CGPoint(x: x + 24, y: y)))
            if let then {
                let dim = Look.attributes(
                    Look.text(13), Look.dim, height: 20, breaking: .byTruncatingTail)
                let at = 24 + box.size.width.rounded(.up) + 10
                layout.add(
                    .init(
                        box: TextBox(
                            NSAttributedString(string: then, attributes: dim),
                            width: max(left - at - 80, 40)),
                        origin: CGPoint(x: x + at, y: y), gap: " "))
            }
            if let since {
                layout.clock = (since, CGRect(x: width - 70, y: y, width: 70, height: 20))
            }
            y += box.size.height
        }

        private mutating func note(
            _ text: String, _ icon: String?, _ tint: NSColor, color: NSColor = Look.dim
        ) {
            if let icon {
                layout.shapes.append(
                    .icon(icon, CGRect(x: x, y: y + 3.5, width: 13, height: 13), tint))
            }
            let inset: CGFloat = icon == nil ? 0 : 21
            let box = TextBox(
                NSAttributedString(
                    string: text, attributes: Look.attributes(Look.text(13), color, height: 20)),
                width: left - inset)
            layout.add(.init(box: box, origin: CGPoint(x: x + inset, y: y)))
            y += box.size.height
        }

        /// Why a turn failed, on a ground of its own.
        private mutating func failure(
            _ text: String, _ hint: String?, _ remedies: [Failed.Remedy]
        ) {
            let whole = (x: x, y: y, width: width)
            (x, y, width) = (x + 14, y + 12, width - 14)
            let look = Look.attributes(Look.text(12.5, weight: .semibold), Look.ink, height: 20)
            let names = remedies.map { remedy in
                let name = NSAttributedString(string: remedy.name, attributes: look)
                return (remedy, name, name.size().width.rounded(.up))
            }
            let room = names.reduce(0) { $0 + $1.2 + 26 + 7 }
            // They stand beside the text, or below it when that leaves too little for it.
            let isBeside = room > 0 && left - 21 - room >= 230
            if isBeside { width -= room }
            layout.shapes.append(
                .icon("xmark", CGRect(x: x, y: y + 4, width: 12, height: 12), Look.bad))
            let ink = Look.attributes(Look.text(14, weight: .semibold), Look.ink, height: 20)
            let box = TextBox(NSAttributedString(string: text, attributes: ink), width: left - 21)
            layout.add(.init(box: box, origin: CGPoint(x: x + 21, y: y)))
            y += box.size.height
            if let hint { under(hint) }
            if isBeside { width += room }
            if room > 0 {
                let high: CGFloat = 30
                if !isBeside { y += 10 }
                var at = isBeside ? width - room + 7 : x + 21
                let line = isBeside ? max((whole.y + 12 + y - high) / 2, whole.y + 7) : y
                for (remedy, name, wide) in names {
                    let rect = CGRect(x: at, y: line, width: wide + 26, height: high)
                    layout.shapes.append(.ground(rect, radius: high / 2, Look.chip))
                    layout.marks.append(
                        (TextBox(name, width: wide + 4), CGPoint(x: at + 13, y: line + 5)))
                    layout.buttons.append(
                        .init(rect: rect, press: .remedy(remedy), name: remedy.name))
                    at = rect.maxX + 7
                }
                if !isBeside { y += high }
            }
            y += 12
            (x, width) = (whole.x, whole.width)
            let ground = CGRect(x: x, y: whole.y, width: left, height: y - whole.y)
            layout.shapes.insert(.ground(ground, radius: 14, Look.failed), at: 0)
        }

        private mutating func under(_ text: String) {
            let dim = Look.attributes(Look.text(13), Look.dim, height: 20)
            let box = TextBox(NSAttributedString(string: text, attributes: dim), width: left - 21)
            layout.add(.init(box: box, origin: CGPoint(x: x + 21, y: y), gap: "\n"))
            y += box.size.height
        }

        // MARK: Markdown

        mutating func markdown(_ text: String, dim: Bool = false) {
            let slabs = Rich.slabs(text)
            // A line that has ended may be a title. Before that, other words may follow.
            let isGrowing = grows && !text.hasSuffix("\n")
            defer { grows = false }
            layout.grows = isGrowing
            bars = []
            for (at, slab) in slabs.enumerated() {
                grows = isGrowing && at == slabs.count - 1
                if at > 0 { y += space(before: slab, after: slabs[at - 1], size: dim ? 13 : 16) }
                let boxes = kept(slab, at: at)
                let first = layout.pieces.count
                draw(slab, boxes: boxes, dim: dim)
                if at > 0, slab.isTight, first < layout.pieces.count {
                    layout.pieces[first].gap = "\n"
                }
                if slab.quotes > 0, first < layout.pieces.count {
                    let lead = String(repeating: "> ", count: slab.quotes)
                    layout.pieces[first].lead = lead + layout.pieces[first].lead
                }
                layout.slabs.append((slab, layout.pieces[first...].map(\.box)))
            }
        }

        /// The boxes that the same slab had.
        private func kept(_ slab: Slab, at: Int) -> [TextBox]? {
            guard let old, old.slabs.indices.contains(at), old.slabs[at].slab == slab else {
                return nil
            }
            // Only the last one that grew has lines that may break in other places now.
            if old.grows, at == old.slabs.count - 1, !grows { return nil }
            // Its colors may have come since.
            if case .code = slab.content { return nil }
            return old.slabs[at].boxes
        }

        /// The level, the size, and the height of a title among text of `size`.
        private func title(_ slab: Slab, _ size: CGFloat) -> (level: Int, CGFloat, CGFloat)? {
            guard slab.isTitle, !grows || slab.isHeading else { return nil }
            var level = 3
            if case .heading(_, let own) = slab.content { level = own }
            let (more, high): (CGFloat, CGFloat) =
                level == 1 ? (1.5, 1.3) : level == 2 ? (1.27, 1.35) : (1.13, 1.45)
            return (level, size * more, (size * more * high).rounded())
        }

        private func space(before slab: Slab, after: Slab, size: CGFloat) -> CGFloat {
            if after.isAlertName { return 0 }
            let own = title(slab, size)?.1
            let room =
                if slab.isTight { 0.45 * size } else if after.isTitle {
                    0.4 * (own ?? size)
                } else if let own { 1.55 * own } else { 0.95 * size }
            // Text is sharp on half points.
            return (room * 2).rounded() / 2
        }

        private mutating func draw(_ slab: Slab, boxes: [TextBox]?, dim: Bool) {
            let start = x
            defer { x = start }
            bars.removeSubrange(min(slab.openQuotes, bars.count)...)
            for quote in bars.count..<max(slab.quotes, bars.count) {
                // Its height is known once the slab is drawn.
                layout.shapes.append(
                    .ground(
                        CGRect(x: x + CGFloat(quote) * 14, y: y, width: 3, height: 0),
                        radius: 1.5,
                        quote == slab.quotes - 1
                            ? slab.alert.map { Look.color(of: $0) } ?? Look.bar : Look.bar))
                bars.append(layout.shapes.count - 1)
            }
            let (size, height): (CGFloat, CGFloat) = dim ? (13, 20) : (16, 26)
            x += CGFloat(slab.quotes) * 14
            if slab.indent > 0 {
                x += (1.55 * size).rounded() + CGFloat(min(slab.indent, 8) - 1) * 22
            }
            let color =
                dim || slab.quotes > 0 && slab.alert == nil
                ? Look.dim : slab.alert == nil ? Look.prose : Look.ink
            switch slab.content {
            case .paragraph(let prose):
                if let alert = slab.alert, slab.isAlertName {
                    write(
                        prose, Look.text(13, weight: .semibold), Look.color(of: alert), 22,
                        box: boxes?.first, lead: nil)
                    break
                }
                if let (_, big, high) = title(slab, size) {
                    write(
                        prose, Look.text(big, weight: .bold), dim ? Look.dim : Look.ink, high,
                        box: boxes?.first, lead: nil)
                    break
                }
                marker(slab, size: size, height: height, color: color)
                write(
                    prose, Look.text(size), color, height, box: boxes?.first,
                    lead: slab.marker.map { indented(slab) + $0 + " " })
            case .heading(let prose, _):
                guard let (level, big, high) = title(slab, size) else { break }
                marker(slab, size: big, height: high, color: color)
                write(
                    prose, Look.text(big, weight: .bold), dim ? Look.dim : Look.ink, high,
                    box: boxes?.first, lead: String(repeating: "#", count: level) + " ")
            case .code(let text, let language): code(text, language)
            case .table(let table): self.table(table, boxes, color)
            case .rule:
                y += 6
                layout.shapes.append(
                    .ground(CGRect(x: x, y: y, width: left, height: 1), radius: 0, Look.hair))
                y += 7
            }
            for at in bars {
                guard case .ground(var rect, let radius, let color) = layout.shapes[at] else {
                    continue
                }
                rect.size.height = y - rect.minY
                layout.shapes[at] = .ground(rect, radius: radius, color)
            }
        }

        private func indented(_ slab: Slab) -> String {
            String(repeating: "  ", count: max(slab.indent - 1, 0))
        }

        private func marker(_ slab: Slab, size: CGFloat, height: CGFloat, color: NSColor) {
            guard let marker = slab.marker else { return }
            if marker == "☑" || marker == "☐" {
                let box = CGRect(
                    x: x - 15 - 0.6 * size, y: y + (height - 15) / 2, width: 15, height: 15)
                layout.shapes.append(
                    marker == "☑"
                        ? .icon("checkmark.square.fill", box, Look.button)
                        : .icon("square", box, Look.dim))
                return
            }
            let mark = NSAttributedString(
                string: marker,
                attributes: Look.attributes(Look.text(size), Look.dim, height: height))
            let box = TextBox(mark, width: 200)
            // A long number comes closer to the text before it sticks out of the column.
            let own = x - box.size.width
            let left = min(max(own - 0.6 * size, x - (1.55 * size).rounded()), own - 4)
            layout.marks.append((box, CGPoint(x: left, y: y)))
        }

        private mutating func write(
            _ prose: Prose, _ font: NSFont, _ color: NSColor, _ height: CGFloat, box: TextBox?,
            lead: String?
        ) {
            let box =
                box
                ?? Pen.box(
                    prose, font, color, height, width: left, isWhole: !grows)
            layout.add(.init(box: box, origin: CGPoint(x: x, y: y), lead: lead ?? ""))
            y += max(box.size.height, height)
        }

        static func box(
            _ prose: Prose, _ font: NSFont, _ color: NSColor, _ height: CGFloat, width: CGFloat,
            isWhole: Bool = true
        ) -> TextBox {
            var plain = Look.attributes(font, color, height: height)
            if isWhole, let style = plain[.paragraphStyle] as? NSMutableParagraphStyle {
                // No word stands alone on the last line. While text grows, words would jump.
                style.lineBreakStrategy = .pushOut
            }
            let text = NSMutableAttributedString(string: prose.text, attributes: plain)
            if font.fontName.contains("Strong") {
                let all = NSRange(location: 0, length: text.length)
                text.addAttribute(.kern, value: -0.006 * font.pointSize, range: all)
            }
            var chips: [NSRange] = []
            for span in prose.spans {
                let range = NSRange(span.range)
                let look = span.look
                var own = font
                if look.isCode {
                    own = Look.mono(font.pointSize * 0.84, bold: look.isStrong)
                    chips.append(range)
                    let room = TextBox.room(beside: own)
                    let all = prose.text as NSString
                    if range.location == 0 || all.character(at: range.location - 1) == 10,
                        let style = (plain[.paragraphStyle] as? NSParagraphStyle)?.mutableCopy()
                            as? NSMutableParagraphStyle
                    {
                        // Its ground begins where the text does.
                        style.firstLineHeadIndent = room
                        text.addAttribute(
                            .paragraphStyle, value: style, range: all.paragraphRange(for: range))
                    }
                    // Room for its ground, so that it doesn't touch what is beside it.
                    for at in [range.location - 1, NSMaxRange(range) - 1] where at >= 0 {
                        text.addAttribute(
                            .kern, value: room, range: NSRange(location: at, length: 1))
                    }
                } else if look.isStrong || look.isEmphasized {
                    own = Look.styled(font, bold: look.isStrong, italic: look.isEmphasized)
                }
                text.addAttribute(.font, value: own, range: range)
                if look.isStrong, color == Look.prose {
                    text.addAttribute(.foregroundColor, value: Look.ink, range: range)
                }
                if look.isStruck {
                    text.addAttribute(
                        .strikethroughStyle, value: NSUnderlineStyle.single.rawValue, range: range)
                }
                if let link = look.link {
                    text.addAttribute(.servoLink, value: link, range: range)
                    if Rich.destination(link) != nil {
                        text.addAttribute(.foregroundColor, value: Look.blue, range: range)
                    }
                }
            }
            return TextBox(text, width: width, chips: chips)
        }

        private mutating func code(_ code: String, _ language: String?) {
            let text = NSMutableAttributedString(
                string: code,
                attributes: Look.attributes(
                    Look.mono(13), Look.ink, height: 21, breaking: .byCharWrapping))
            if let language {
                if let colors = Painter.shared.colors(of: code, language) {
                    Pen.color(text, colors)
                } else {
                    layout.plain.append((code, language))
                    // While it grows, what was there keeps its colors.
                    if let before = earlier(of: code) { Pen.color(text, before) }
                }
            }
            let top = y
            let ground = layout.shapes.count
            let name = NSAttributedString(
                string: language.map(Words.language) ?? "",
                attributes: Look.attributes(Look.text(12), Look.dim, height: 18))
            layout.marks.append((TextBox(name, width: left - 58), CGPoint(x: x + 14, y: y + 7)))
            layout.buttons.append(
                .init(
                    rect: CGRect(x: x + left - 30, y: y + 5, width: 22, height: 22),
                    press: .copy(code), name: "Copy the code"))
            y += 32
            let box = TextBox(text, width: left - 28)
            layout.add(
                .init(box: box, origin: CGPoint(x: x + 14, y: y + 2), isCode: true))
            y += box.size.height + 14
            layout.shapes.insert(
                .ground(CGRect(x: x, y: top, width: left, height: y - top), radius: 12, Look.paper),
                at: ground)
            layout.codes.append(text)
        }

        /// The colors that a shorter piece of `code` had in the layout before.
        private func earlier(of code: String) -> NSAttributedString? {
            guard let old, old.codes.indices.contains(layout.codes.count) else { return nil }
            let before = old.codes[layout.codes.count]
            return code.hasPrefix(before.string) ? before : nil
        }

        private static func color(_ text: NSMutableAttributedString, _ before: NSAttributedString) {
            let all = NSRange(location: 0, length: min(before.length, text.length))
            before.enumerateAttributes(in: all) { look, range, _ in
                for key in [NSAttributedString.Key.foregroundColor, .font] {
                    if let value = look[key] { text.addAttribute(key, value: value, range: range) }
                }
            }
        }

        private static func color(_ text: NSMutableAttributedString, _ colors: Colored) {
            for span in colors.spans where span.range.upperBound <= text.length {
                let range = NSRange(span.range)
                text.addAttribute(.foregroundColor, value: Look.color(of: span.kind), range: range)
                if span.kind == .keyword || span.kind == .comment {
                    text.addAttribute(.font, value: Look.mono(13, italic: true), range: range)
                }
            }
        }

        private mutating func table(_ table: Slab.Table, _ boxes: [TextBox]?, _ color: NSColor) {
            let count = table.rows.map(\.count).max() ?? 0
            guard count > 0 else { return }
            let gap: CGFloat = 20
            let side: CGFloat = 14
            let room = left - 2 * side - gap * CGFloat(count - 1)
            var widths = [CGFloat](repeating: 24, count: count)
            for (at, row) in table.rows.enumerated() {
                for (column, cell) in row.enumerated() {
                    let font = Look.text(15, weight: at == 0 ? .semibold : .regular)
                    // Code in it is wider, and one long cell doesn't need all the room.
                    let wide = NSAttributedString(string: cell.text, attributes: [.font: font])
                        .size().width
                    widths[column] = max(widths[column], min(wide * 1.08 + 2, 900))
                }
            }
            let sum = widths.reduce(0, +)
            if sum > room {
                // Narrow columns stay as they are, and the others share what is left.
                let fair = room / CGFloat(count)
                let narrow = widths.filter { $0 <= fair }.reduce(0, +)
                let wide = sum - narrow
                widths = widths.map { $0 <= fair ? $0 : max($0 / wide * (room - narrow), 40) }
            }
            var kept = boxes?.makeIterator()
            let begin = x
            let top = y
            let ground = layout.shapes.count
            // It is as wide as the text around it.
            let spare = max(room - widths.reduce(0, +), 0) / CGFloat(count)
            widths = widths.map { $0 + spare }
            for (at, row) in table.rows.enumerated() {
                if at > 0 {
                    layout.shapes.append(
                        .ground(
                            CGRect(x: begin, y: y, width: left, height: 1), radius: 0, Look.hair))
                }
                y += 7
                var high: CGFloat = 22
                var across = begin + side
                for (column, cell) in row.enumerated() {
                    let font = Look.text(15, weight: at == 0 ? .semibold : .regular)
                    let box =
                        kept?.next() ?? Pen.box(cell, font, color, 22, width: widths[column])
                    let end = table.sides.indices.contains(column) ? table.sides[column] : .left
                    let free = max(widths[column] - box.size.width, 0)
                    let shift = end == .right ? free : end == .center ? free / 2 : 0
                    layout.add(
                        .init(
                            box: box, origin: CGPoint(x: across + shift, y: y),
                            gap: column == 0 ? "\n" : "\t"))
                    high = max(high, box.size.height)
                    across += widths[column] + gap
                }
                y += high + 7
                if at == 0 {
                    layout.shapes.insert(
                        .top(
                            CGRect(x: begin, y: top, width: left, height: y - top), radius: 10,
                            Look.chip), at: ground)
                }
            }
            layout.shapes.append(
                .frame(
                    CGRect(x: begin, y: top, width: left, height: y - top), radius: 10, Look.hair))
        }
    }
}
