import AppKit
import ServoKit
import ServoProtocol
import SwiftUI

/// A session: what was said, what is asked, and the field.
struct SessionView: View {
    @Bindable var conversation: Conversation
    let place: Place
    let desk: Desk

    @State private var fieldHeight: CGFloat = 34
    @State private var foot: CGFloat = 120
    /// A question is there, and the owner writes an ordinary message all the same.
    @State private var isOrdinary = false
    @State private var pick = Int.random(in: 0..<1000)
    @State private var offers: Servo.ModelOffers?
    @FocusState private var isOnCard: Bool
    @Environment(\.accessibilityReduceMotion) private var isStill

    var body: some View {
        GeometryReader { room in
            ZStack(alignment: conversation.isNew ? .center : .bottom) {
                if !conversation.isNew {
                    ReaderView(
                        conversation: conversation, reading: place.reading,
                        top: room.safeAreaInsets.top + 8, bottom: foot + 8,
                        spending: conversation.spending
                    ) { place.focus.type($0) }
                    .ignoresSafeArea()
                    .overlay(alignment: .top) { pinned }
                }
                VStack(spacing: 0) {
                    if conversation.isNew { heading }
                    footer(most: max(room.size.height / 2, 80))
                }
                .frame(maxWidth: Look.column)
                .onGeometryChange(for: CGFloat.self) {
                    $0.size.height
                } action: {
                    foot = $0
                }
                .overlay(alignment: .top) { toEnd.offset(y: -44) }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .animation(isStill ? nil : .smooth(duration: 0.28), value: conversation.isNew)
        }
        .onChange(of: conversation.isWorking) { pick += 1 }
        .onChange(of: conversation.asks.first?.id) { isOrdinary = false }
        .onChange(of: place.cardCalls) { isOnCard = true }
        .task { place.focus.take() }
        .task(id: conversation.isNew ? conversation.root : nil) { await loadOffers() }
    }

    private func loadOffers() async {
        if let got = try? await conversation.offers(), !Task.isCancelled { offers = got }
    }

    private var heading: some View {
        Text("New session in \(desk.name(ofWorkspace: conversation.root))")
            .font(.system(size: 22, weight: .semibold))
            .lineLimit(2).multilineTextAlignment(.center)
            .padding(.bottom, 20)
    }

    // MARK: Over the conversation

    @ViewBuilder private var pinned: some View {
        if let text = place.reading.pinned {
            HStack {
                Spacer(minLength: 0)
                Button(action: place.reading.goToQuestion) {
                    Text(text).font(.system(size: 13)).lineLimit(1)
                        .padding(.horizontal, 14).frame(height: 32)
                }
                .buttonStyle(.plain)
                .glassEffect(.regular.interactive(), in: .capsule)
                .help("Go to this message")
            }
            .padding(.horizontal, Look.margin).padding(.top, 8)
            .frame(maxWidth: Look.column)
        }
    }

    @ViewBuilder private var toEnd: some View {
        if place.reading.isAway, !conversation.isNew {
            Button(action: place.reading.goToEnd) {
                HStack(spacing: 6) {
                    Image(systemName: "arrow.down").font(.system(size: 12, weight: .semibold))
                    if place.reading.new > 0 {
                        Text("\(place.reading.new) new").font(.system(size: 13)).monospacedDigit()
                    }
                }
                .padding(.horizontal, 12).frame(height: 32)
            }
            .buttonStyle(.plain)
            .glassEffect(.regular.interactive(), in: .capsule)
            .help("Go to the end").accessibilityLabel("Go to the end")
        }
    }

    // MARK: At the foot

    private var question: Ask.Question? { conversation.asks.first?.question }
    private var isAnswering: Bool { question != nil && !isOrdinary }

    private func footer(most: CGFloat) -> some View {
        VStack(spacing: 8) {
            if let need = need {
                NeedCard(conversation: conversation, need: need)
            } else if let ask = conversation.asks.first {
                AskCard(
                    conversation: conversation, ask: ask, count: conversation.asks.count,
                    focus: $isOnCard)
            }
            if case .crashed(let problem) = conversation.stage { crashed(problem) }
            if let notice = conversation.notice {
                NoticeLine(problem: notice) { conversation.notice = nil }
            }
            ForEach(conversation.unsent, id: \.id) { left in
                line("Not sent", left.text, "Send") { conversation.sendUnsent(left.id) }
            }
            ForEach(conversation.queue, id: \.id) { next in
                line(next.steering ? "Now" : "Next", next.text, "Take back") {
                    conversation.take(next.id)
                }
            }
            if let ask = conversation.asks.first, ask.question != nil { answering(ask) }
            field(most: most)
            UnderField(
                conversation: conversation, desk: desk, place: place, offers: offers,
                load: loadOffers)
        }
        .padding(.horizontal, 20).padding(.bottom, 12)
    }

    private var need: NeedCard.Need? {
        guard case .needs(let need) = conversation.stage else { return nil }
        return switch need {
        case .trust(let it):
            .trust(digest: it.digest, root: it.root, files: it.files, keys: it.keys)
        case .provider: .provider
        case .stopOld(let it): .oldHost(version: it.version)
        case .locked(let it): .elsewhere(pid: it.pid)
        case .newer: .unknown
        }
    }

    private func crashed(_ problem: Problem?) -> some View {
        NoticeLine(
            problem: problem ?? Problem("This session stopped without a word"), act: "Open again",
            close: conversation.openAgain)
    }

    private func line(_ what: String, _ text: String, _ act: String, _ action: @escaping () -> Void)
        -> some View
    {
        HStack(spacing: 9) {
            Text(what).fontWeight(.semibold).foregroundStyle(Color.need)
            Text(text).lineLimit(1).truncationMode(.tail).help(text)
            Spacer(minLength: 8)
            Button(act, action: action).buttonStyle(.plain).foregroundStyle(Color.dim)
        }
        .font(.system(size: 13)).padding(.leading, 16).padding(.trailing, 6).frame(height: 24)
    }

    private func answering(_ ask: Ask) -> some View {
        HStack(spacing: 9) {
            Text(isOrdinary ? "Writing a message" : "Answering: \(ask.title)")
                .lineLimit(1).foregroundStyle(Color.need)
            Spacer(minLength: 8)
            Button(isOrdinary ? "Answer instead" : "Write a message instead") {
                isOrdinary.toggle()
            }
            .buttonStyle(.plain).foregroundStyle(Color.dim)
        }
        .font(.system(size: 13)).padding(.leading, 16).padding(.trailing, 6).frame(height: 24)
    }

    private var isEmpty: Bool {
        conversation.draft.allSatisfy(\.isWhitespace)
    }

    private func field(most: CGFloat) -> some View {
        HStack(alignment: .bottom, spacing: 8) {
            FieldView(
                text: $conversation.draft, hint: hint, most: most, height: $fieldHeight,
                focus: place.focus, pressed: pressed
            )
            .frame(height: fieldHeight)
            // Its last line is beside the middle of the button.
            .padding(.leading, 11).padding(.bottom, 2)
            sendButton
        }
        .padding(7)
        .glassEffect(.regular, in: .rect(cornerRadius: 24))
        .contentShape(.rect(cornerRadius: 24))
        .onTapGesture { place.focus.take() }
    }

    private var hint: String {
        if isAnswering { return "Your answer" }
        if conversation.isNew {
            let now = Date.now
            return Words.opener(
                hour: Calendar.current.component(.hour, from: now),
                isWeekend: Calendar.current.isDateInWeekend(now), pick: pick)
        }
        return Words.nudge(isWorking: conversation.isWorking, pick: pick)
    }

    @ViewBuilder private var sendButton: some View {
        let stops = conversation.isWorking && isEmpty
        Button {
            if stops { conversation.stop() } else { send(nil) }
        } label: {
            Image(systemName: stops ? "stop.fill" : "arrow.up")
                .font(.system(size: stops ? 12 : 15, weight: .bold))
                .foregroundStyle(stops ? Color.white : isEmpty ? Color.dim : .onAccent)
                .frame(width: 34, height: 34)
                .background(
                    stops ? Color.bad : isEmpty ? Color(nsColor: Look.chip) : .accent, in: .circle
                )
                .contentTransition(isStill ? .identity : .symbolEffect(.replace))
        }
        .buttonStyle(.plain)
        .disabled(isEmpty && !stops)
        .help(stops ? "Stop (⌘.)" : sendHelp)
        .accessibilityLabel(stops ? "Stop" : "Send")
    }

    private var sendHelp: String {
        guard conversation.isWorking, !isAnswering else { return "Send (⏎)" }
        return conversation.usualWay == .steer
            ? "Send into this turn (⏎), or after it (⌘⏎)"
            : "Send after this turn (⏎), or into it (⌘⏎)"
    }

    private func pressed(_ key: FieldText.Key) -> Bool {
        switch key {
        case .send: send(nil)
        case .sendOtherWay: send(conversation.usualWay.other)
        case .escape:
            if conversation.notice != nil {
                conversation.notice = nil
            } else {
                conversation.stop()
            }
        }
        return true
    }

    private func send(_ way: Conversation.Way?) {
        guard !isEmpty else { return }
        if isAnswering, let question {
            let text = conversation.draft
            conversation.draft = ""
            conversation.reply(to: question, text)
            return
        }
        place.reading.goToEnd()
        conversation.send(way)
    }
}

/// Something that went wrong, with what can be done.
struct NoticeLine: View {
    let problem: Problem
    var act = "Close"
    let close: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 9) {
            Image(systemName: "exclamationmark.triangle").foregroundStyle(Color.need)
            VStack(alignment: .leading, spacing: 2) {
                Text(problem.message)
                if let hint = problem.hint { Text(hint).foregroundStyle(Color.dim) }
            }
            .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            Spacer(minLength: 8)
            Button(act, action: close).buttonStyle(.plain).foregroundStyle(Color.dim)
        }
        .font(.system(size: 13)).lineSpacing(2)
        .padding(.horizontal, 14).padding(.vertical, 10)
        .background(Color.paper, in: .rect(cornerRadius: 14))
        .accessibilityElement(children: .combine)
    }
}
