import AppKit
import ServoKit
import SwiftUI

/// What Servo asks, between the conversation and the field.
struct AskCard: View {
    let conversation: Conversation
    let ask: Ask
    /// How many wait, with this one.
    let count: Int
    /// Another card, or none, has the keyboard.
    var focus: FocusState<Bool>.Binding

    @State private var gate = Gate()
    /// Changes when the gate opens, which nothing else tells.
    @State private var isReady = false
    @State private var picked: Set<String> = []
    @State private var edits: [Ask.Rule: RuleEdit] = [:]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline) {
                Text(ask.title)
                    .font(.servo(15, .semibold))
                    .textSelection(.enabled)
                Spacer(minLength: 12)
                if count > 1 {
                    Text("1 of \(count)").font(.servo(13)).foregroundStyle(Color.dim)
                        .monospacedDigit()
                }
                if let question = ask.question {
                    Button("Skip") {
                        guard gate.isReady() else { return }
                        conversation.decline(question)
                    }
                    .buttonStyle(WordButton()).font(.servo(13))
                    .focused(focus).disabled(!isReady)
                    .padding(.leading, count > 1 ? 8 : 0)
                    .help("Tell the model that you don't answer")
                }
            }
            if !ask.reasons.isEmpty {
                Text(ask.reasons.joined(separator: "\n"))
                    .font(.servo(13)).lineSpacing(3).foregroundStyle(Color.dim)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let warning = ask.warning {
                Label(warning, systemImage: "exclamationmark.triangle.fill")
                    .font(.servo(13)).foregroundStyle(Color.need)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let page = ask.page {
                CommandPaper(command: page, marks: ask.marks, sign: nil) { gate.read(ask.id) }
                    .id(ask)
            }
            if let command = ask.command {
                CommandPaper(command: command, marks: ask.marks) { gate.read(ask.id) }
                    .id(ask)
            }
            if !ask.rules.isEmpty { rules }
            if let question = ask.question { choices(of: question) } else { buttons }
        }
        .padding(EdgeInsets(top: 16, leading: 16, bottom: 14, trailing: 16))
        .glassEffect(.regular, in: .rect(cornerRadius: 24))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Servo is asking")
        .onChange(of: ask, initial: true) { _, new in
            isReady = false
            picked = []
            edits = [:]
            gate.show(new)
            AccessibilityNotification.Announcement("Servo is asking: \(new.title)").post()
        }
        .task(id: ask) {
            try? await Task.sleep(for: Gate.pause)
            if !Task.isCancelled { isReady = true }
        }
    }

    /// What `This session` and `Always` would allow from now on, which the owner can change.
    private var rules: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(ask.rules, id: \.self) { rule in
                RuleRow(conversation: conversation, rule: rule, edit: edit(of: rule))
            }
        }
        .disabled(!isReady)
    }

    private func edit(of rule: Ask.Rule) -> Binding<RuleEdit> {
        Binding {
            edits[rule] ?? RuleEdit(glob: rule.glob)
        } set: {
            edits[rule] = $0
        }
    }

    /// The globs as they stand, when each covers what the card asks about.
    private var globs: [String]? {
        let written = ask.rules.map { edits[$0] ?? RuleEdit(glob: $0.glob) }
        return written.allSatisfy(\.isGood) ? written.map(\.glob) : nil
    }

    private var buttons: some View {
        HStack(spacing: 8) {
            ForEach(ask.choices) { choice in
                if choice.kind == .no {
                    button(choice).focused(focus)
                    if gate.isUnread {
                        Text("Read the command to its end to allow it")
                            .font(.servo(12)).foregroundStyle(Color.dim)
                    }
                    Spacer(minLength: 8)
                } else {
                    button(choice)
                }
            }
        }
    }

    @ViewBuilder private func button(_ choice: Ask.Choice) -> some View {
        let isLast = choice == ask.choices.last && choice.kind != .no
        // Only these two keep a rule.
        let lasts = !ask.rules.isEmpty && (choice.kind == .always || choice.kind == .session)
        let detail = lasts ? globs?.joined(separator: ", ") : choice.detail
        Button(choice.name) {
            guard gate.allows(choice.kind) else { return }
            guard lasts else { return conversation.answer(ask, with: choice) }
            if let globs { conversation.answer(ask, with: choice, globs: globs) }
        }
        .buttonStyle(CardButton(isProminent: isLast))
        .disabled(!isReady || !gate.allows(choice.kind) || lasts && globs == nil)
        .help(detail.map { "\(choice.name): \($0)" } ?? choice.name)
        .accessibilityHint(detail ?? "")
    }

    @ViewBuilder private func choices(of question: Ask.Question) -> some View {
        if gate.isUnread {
            Text("Read it to its end to choose")
                .font(.servo(12)).foregroundStyle(Color.dim)
        }
        VStack(alignment: .leading, spacing: 4) {
            ForEach(Array(question.choices.enumerated()), id: \.offset) { index, choice in
                Button {
                    guard gate.takes(index, of: question) else { return }
                    if question.takesSeveral {
                        if picked.remove(choice) == nil { picked.insert(choice) }
                    } else {
                        conversation.reply(to: question, choices: [choice])
                    }
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 9) {
                        if question.takesSeveral {
                            Image(
                                systemName: picked.contains(choice)
                                    ? "checkmark.square.fill" : "square"
                            )
                            .foregroundStyle(picked.contains(choice) ? Color.accent : .dim)
                        }
                        Text(Seen.spelled(choice)).multilineTextAlignment(.leading)
                        Spacer(minLength: 0)
                        if !question.takesSeveral {
                            Image(systemName: "chevron.right")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(Color.dim)
                        }
                    }
                    .font(.servo(14))
                    .padding(.leading, 14).padding(.trailing, 12).padding(.vertical, 8)
                    .frame(minHeight: 38).contentShape(.rect)
                }
                .buttonStyle(RowButton())
                .disabled(gate.isUnread && index != question.choices.count - 1)
                .accessibilityAddTraits(picked.contains(choice) ? .isSelected : [])
            }
        }
        .disabled(!isReady)
        if question.takesSeveral {
            HStack(spacing: 8) {
                Spacer(minLength: 8)
                Button("Answer") {
                    guard gate.isReady() else { return }
                    // In the order that the model named them.
                    conversation.reply(
                        to: question, choices: question.choices.filter(picked.contains))
                }
                .buttonStyle(CardButton(isProminent: true))
                .disabled(picked.isEmpty && !question.allowsBlank)
            }
            .disabled(!isReady)
        }
    }
}

/// A rule as the owner has written it so far.
struct RuleEdit: Equatable {
    var glob: String
    /// Whether Servo was asked about it as it stands. What Servo suggested itself is good.
    var isChecked = true
    /// Why it can't be the rule.
    var objection: String?

    var isGood: Bool { isChecked && objection == nil }
}

/// One rule, in a field.
private struct RuleRow: View {
    let conversation: Conversation
    let rule: Ask.Rule
    @Binding var edit: RuleEdit

    var body: some View {
        Grid(alignment: .topLeading, horizontalSpacing: 10, verticalSpacing: 5) {
            GridRow(alignment: .firstTextBaseline) {
                Text(rule.lead).fixedSize().foregroundStyle(Color.ink)
                // All of a rule is in view, on as many lines as it takes.
                TextField("What to allow", text: text, axis: .vertical)
                    .textFieldStyle(.plain).labelsHidden().lineLimit(1...)
                    // With a little too little room, its last line would be left out.
                    .fixedSize(horizontal: false, vertical: true)
                    .font(.code(12.5)).foregroundStyle(Color.ink)
                    .autocorrectionDisabled()
                    .padding(.horizontal, 10).padding(.vertical, 6)
                    .frame(minWidth: 120, maxWidth: .infinity, minHeight: 30)
                    .background(Color.paper, in: .rect(cornerRadius: 8))
                    .overlay { RoundedRectangle(cornerRadius: 8).strokeBorder(Color.hair) }
                    .accessibilityLabel("What This session and Always allow")
            }
            GridRow {
                Color.clear.gridCellUnsizedAxes([.horizontal, .vertical])
                verdict.font(.servo(12.5))
            }
        }
        .font(.servo(13)).foregroundStyle(Color.dim).padding(.horizontal, 4)
        .task(id: edit.glob) { await check() }
    }

    private var verdict: some View {
        Text(edit.objection ?? rule.covers(edit.glob))
            .foregroundStyle(edit.objection == nil ? Color.dim : .bad)
            .fixedSize(horizontal: false, vertical: true)
    }

    private var text: Binding<String> {
        Binding {
            edit.glob
        } set: { new in
            // A rule is one line, whatever was pasted.
            let new = new.replacing("\n", with: " ")
            guard new != edit.glob else { return }
            // What it said about the text before stands until there is an answer about this one.
            edit = RuleEdit(glob: new, isChecked: false, objection: edit.objection)
        }
    }

    private func check() async {
        guard !edit.isChecked else { return }
        try? await Task.sleep(for: .milliseconds(150))
        let glob = edit.glob
        guard !Task.isCancelled else { return }
        let objection = await conversation.objection(to: glob, for: rule)
        // It may have been changed while Servo thought.
        guard !Task.isCancelled, glob == edit.glob else { return }
        edit = RuleEdit(glob: glob, isChecked: true, objection: objection)
    }
}

/// The whole command, or the page of a question. It scrolls when it is long, and says when its end was in view.
private struct CommandPaper: View {
    let command: String
    let marks: [Range<Int>]
    /// What stands before it.
    var sign: String? = "$"
    let read: () -> Void

    @State private var height: CGFloat = 40

    var body: some View {
        ScrollView {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                if let sign {
                    Text(sign).foregroundStyle(Color.accent).accessibilityHidden(true)
                }
                Text(marked).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .font(.code(13)).lineSpacing(4)
            .padding(.horizontal, 14).padding(.vertical, 11)
            .onGeometryChange(for: CGFloat.self) {
                $0.size.height
            } action: {
                height = $0
            }
            // VoiceOver gets here only past the rest.
            .accessibilityAction(named: "I have read all of it", read)
        }
        .frame(height: min(height, 220))
        .background(Color.paper, in: .rect(cornerRadius: 12))
        .onScrollGeometryChange(for: Bool.self) { place in
            place.contentSize.height > 0 && place.containerSize.height > 0
                && place.contentOffset.y + place.containerSize.height >= place.contentSize.height
                    - 4
        } action: { _, isAtEnd in
            if isAtEnd { read() }
        }
        .scrollIndicators(.visible)
    }

    private var marked: AttributedString {
        var text = AttributedString(command)
        for mark in marks {
            let bytes = command.utf8
            guard
                let start = bytes.index(
                    bytes.startIndex, offsetBy: mark.lowerBound, limitedBy: bytes.endIndex),
                let end = bytes.index(
                    bytes.startIndex, offsetBy: mark.upperBound, limitedBy: bytes.endIndex),
                let from = AttributedString.Index(start, within: text),
                let to = AttributedString.Index(end, within: text), from < to
            else { continue }
            text[from..<to].backgroundColor = Color(nsColor: Look.marked)
        }
        return text
    }
}

struct CardButton: ButtonStyle {
    var isProminent: Bool
    @Environment(\.isEnabled) private var isEnabled
    @State private var isOver = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.servo(13, isProminent ? .semibold : .medium))
            .foregroundStyle(isProminent ? Color.onButton : .ink)
            .padding(.horizontal, isProminent ? 18 : 14)
            .frame(height: 32)
            .background {
                if isProminent {
                    MainGround(shape: .capsule, isOver: isOver, isPressed: configuration.isPressed)
                } else {
                    Capsule().fill(Color.chip)
                        .overlay { if isOver { Capsule().fill(Color.over) } }
                }
            }
            .opacity(isEnabled ? 1 : 0.4)
            .scaleEffect(configuration.isPressed ? 0.96 : 1)
            .contentShape(.capsule)
            .onHover { isOver = $0 && isEnabled }
            .hand(isEnabled)
    }
}

struct RowButton: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    @State private var isOver = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(
                Color(nsColor: configuration.isPressed || isOver ? Look.chip : Look.over),
                in: .rect(cornerRadius: 12)
            )
            .onHover { isOver = $0 && isEnabled }
            .hand(isEnabled)
    }
}

/// What Servo needs before it opens the session.
struct NeedCard: View {
    let conversation: Conversation
    let need: Need

    enum Need: Equatable {
        case trust(digest: String, root: String, files: [String], keys: [String])
        case provider
        case oldHost(version: String)
        case elsewhere(pid: Int?)
        case unknown
    }

    @State private var isReady = false
    @State private var height: CGFloat = 40

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(title).font(.servo(15, .semibold))
            Text(why).font(.servo(13)).lineSpacing(3).foregroundStyle(Color.dim)
                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            if !things.isEmpty {
                ScrollView {
                    Text(things.joined(separator: "\n"))
                        .font(.code(13)).lineSpacing(4)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 14).padding(.vertical, 11)
                        .onGeometryChange(for: CGFloat.self) {
                            $0.size.height
                        } action: {
                            height = $0
                        }
                }
                .frame(height: min(height, 180))
                .background(Color.paper, in: .rect(cornerRadius: 12))
            }
            HStack(spacing: 8) { buttons }.disabled(!isReady)
        }
        .padding(EdgeInsets(top: 16, leading: 16, bottom: 14, trailing: 16))
        .glassEffect(.regular, in: .rect(cornerRadius: 24))
        .accessibilityElement(children: .contain)
        .task(id: need) {
            isReady = false
            try? await Task.sleep(for: Gate.pause)
            if !Task.isCancelled { isReady = true }
        }
    }

    @ViewBuilder private var buttons: some View {
        switch need {
        case .trust(let digest, _, _, _):
            Button("Don't trust") { conversation.answer(trust: digest, accept: false) }
                .buttonStyle(CardButton(isProminent: false))
            Spacer(minLength: 8)
            Button("Cancel") { conversation.dismissNeed() }
                .buttonStyle(CardButton(isProminent: false))
            Button("Trust this folder") { conversation.answer(trust: digest, accept: true) }
                .buttonStyle(CardButton(isProminent: true))
        case .oldHost:
            Button("Cancel") { conversation.dismissNeed() }
                .buttonStyle(CardButton(isProminent: false))
            Spacer(minLength: 8)
            Button("Stop it and open") { conversation.stopOld() }
                .buttonStyle(CardButton(isProminent: true))
        case .provider, .elsewhere, .unknown:
            Button("Cancel") { conversation.dismissNeed() }
                .buttonStyle(CardButton(isProminent: false))
            Spacer(minLength: 8)
            Button("Try again") { conversation.openAgain() }
                .buttonStyle(CardButton(isProminent: true))
        }
    }

    private var title: String {
        switch need {
        case .trust(_, let root, _, _): "Do you trust \(Seen.spelled(short(root)))?"
        case .provider: "No model is set up yet"
        case .oldHost(let version): "This session runs with Servo \(Seen.spelled(version))"
        case .elsewhere: "Another Servo has this session open"
        case .unknown: "Servo needs something that this app doesn't know"
        }
    }

    private var why: String {
        switch need {
        case .trust: "It has files that change what Servo does and can run commands."
        case .provider: "Run `servo` in a terminal once to choose a provider and a model."
        case .oldHost: "It has to stop before this version can open it. What it is doing ends."
        case .elsewhere(let pid):
            "Close it there first." + (pid.map { " It is the process \($0)." } ?? "")
        case .unknown: "Update the app."
        }
    }

    private var things: [String] {
        guard case .trust(_, _, let files, let keys) = need else { return [] }
        return (files + keys).map(Seen.spelled)
    }
}
