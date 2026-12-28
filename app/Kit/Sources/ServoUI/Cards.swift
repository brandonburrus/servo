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

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline) {
                Text(ask.title)
                    .font(.system(size: 15, weight: .semibold))
                    .textSelection(.enabled)
                Spacer(minLength: 12)
                if count > 1 {
                    Text("1 of \(count)").font(.system(size: 13)).foregroundStyle(Color.dim)
                        .monospacedDigit()
                }
                if let question = ask.question {
                    Button("Skip") {
                        guard gate.isReady() else { return }
                        conversation.decline(question)
                    }
                    .buttonStyle(.plain).font(.system(size: 13)).foregroundStyle(Color.dim)
                    .focused(focus).disabled(!isReady)
                    .padding(.leading, count > 1 ? 8 : 0)
                    .help("Tell the model that you don't answer")
                }
            }
            if !ask.reasons.isEmpty {
                Text(ask.reasons.joined(separator: "\n"))
                    .font(.system(size: 13)).lineSpacing(3).foregroundStyle(Color.dim)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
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
            gate.show(new)
            AccessibilityNotification.Announcement("Servo is asking: \(new.title)").post()
        }
        .task(id: ask) {
            try? await Task.sleep(for: Gate.pause)
            if !Task.isCancelled { isReady = true }
        }
    }

    /// What `This session` and `Always` would allow from now on.
    private var rules: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(ask.rules, id: \.self) { rule in
                HStack(alignment: .firstTextBaseline, spacing: 9) {
                    Text(rule.lead)
                    Text(rule.glob).font(.system(size: 12.5, design: .monospaced))
                        .foregroundStyle(Color.ink).textSelection(.enabled)
                        .padding(.horizontal, 10).padding(.vertical, 5)
                        .background(Color.paper, in: .rect(cornerRadius: 8))
                    Text(rule.covers)
                }
                .accessibilityElement(children: .combine)
            }
        }
        .font(.system(size: 13)).foregroundStyle(Color.dim)
    }

    private var buttons: some View {
        HStack(spacing: 8) {
            ForEach(ask.choices) { choice in
                if choice.kind == .no {
                    button(choice).focused(focus)
                    if gate.isUnread {
                        Text("Read the command to its end to allow it")
                            .font(.system(size: 12)).foregroundStyle(Color.dim)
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
        Button(choice.name) {
            guard gate.allows(choice.kind) else { return }
            conversation.answer(ask, with: choice)
        }
        .buttonStyle(CardButton(isProminent: isLast))
        .disabled(!isReady || !gate.allows(choice.kind))
        .help(choice.detail.map { "\(choice.name): \($0)" } ?? choice.name)
        .accessibilityHint(choice.detail ?? "")
    }

    @ViewBuilder private func choices(of question: Ask.Question) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(question.choices, id: \.self) { choice in
                Button {
                    guard gate.isReady() else { return }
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
                    .font(.system(size: 14))
                    .padding(.horizontal, 12).padding(.vertical, 8)
                    .contentShape(.rect)
                }
                .buttonStyle(RowButton())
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

/// The whole command. It scrolls when it is long, and says when its end was in view.
private struct CommandPaper: View {
    let command: String
    let marks: [Range<Int>]
    let read: () -> Void

    @State private var height: CGFloat = 40

    var body: some View {
        ScrollView {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text("$").foregroundStyle(Color.dim).accessibilityHidden(true)
                Text(marked).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .font(.system(size: 13, design: .monospaced)).lineSpacing(4)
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

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 13, weight: isProminent ? .semibold : .medium))
            .foregroundStyle(isProminent ? Color.onAccent : .ink)
            .padding(.horizontal, isProminent ? 18 : 14)
            .frame(height: 32)
            .background(isProminent ? Color.accent : Color(nsColor: Look.chip), in: .capsule)
            .opacity(isEnabled ? (configuration.isPressed ? 0.7 : 1) : 0.4)
            .contentShape(.capsule)
    }
}

struct RowButton: ButtonStyle {
    @State private var isOver = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(
                Color(nsColor: Look.chip).opacity(
                    configuration.isPressed ? 1.6 : isOver ? 1.2 : 0.7),
                in: .rect(cornerRadius: 10)
            )
            .onHover { isOver = $0 }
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
            Text(title).font(.system(size: 15, weight: .semibold))
            Text(why).font(.system(size: 13)).lineSpacing(3).foregroundStyle(Color.dim)
                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            if !things.isEmpty {
                ScrollView {
                    Text(things.joined(separator: "\n"))
                        .font(.system(size: 13, design: .monospaced)).lineSpacing(4)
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
