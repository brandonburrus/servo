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
                        spending: conversation.spending, failed: conversation.failed
                    ) { place.focus.type($0) }
                    .modifier(ReaderPointer(reading: place.reading))
                    // At its sides is the sidebar, which would move the middle.
                    .ignoresSafeArea(edges: .vertical)
                    ground
                    head(height: room.safeAreaInsets.top)
                }
                VStack(spacing: 0) {
                    if conversation.isNew { heading }
                    footer(most: max(room.size.height / 2, 80))
                }
                .frame(maxWidth: Look.column + 2 * Look.margin)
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
        .onChange(of: place.cardCalls) { isOnCard = true }
        .task { place.focus.take() }
        .task(id: conversation.isNew ? conversation.root : nil) { await loadOffers() }
    }

    private func loadOffers() async {
        if let got = try? await conversation.offers(), !Task.isCancelled { offers = got }
    }

    private var heading: some View {
        Text("New session in \(desk.name(ofWorkspace: conversation.root))")
            .font(.servo(24, .semibold))
            .lineLimit(2).multilineTextAlignment(.center)
            .padding(.bottom, 20)
    }

    // MARK: Over the conversation

    /// Hides the conversation behind the field and what is below it.
    private var ground: some View {
        VStack(spacing: 0) {
            LinearGradient(
                colors: [Color.base.opacity(0), .base], startPoint: .top, endPoint: .bottom
            )
            .frame(height: 32)
            Color.base.frame(height: fieldHeight + 34)
        }
        .frame(maxWidth: Look.column + 2 * Look.margin)
        .allowsHitTesting(false).accessibilityHidden(true)
    }

    /// Hides it behind the title bar, which has no ground of its own.
    private func head(height: CGFloat) -> some View {
        VStack(spacing: 0) {
            Color.base.frame(height: height)
            LinearGradient(
                colors: [.base, Color.base.opacity(0)], startPoint: .top, endPoint: .bottom
            )
            .frame(height: 16)
            Spacer(minLength: 0)
        }
        .ignoresSafeArea(edges: .top)
        .allowsHitTesting(false).accessibilityHidden(true)
    }

    @ViewBuilder private var toEnd: some View {
        if place.reading.isAway, !conversation.isNew {
            Button(action: place.reading.goToEnd) {
                HStack(spacing: 6) {
                    Image(systemName: "arrow.down").font(.system(size: 12, weight: .semibold))
                    if place.reading.new > 0 {
                        Text("\(place.reading.new) new").font(.servo(13)).monospacedDigit()
                    }
                }
                .padding(.horizontal, 12).frame(height: 32)
            }
            .buttonStyle(.plain).hand()
            .glassEffect(.regular.interactive(), in: .capsule)
            .help("Go to the end").accessibilityLabel("Go to the end")
        }
    }

    // MARK: At the foot

    private var question: Ask.Question? { conversation.asks.first?.question }
    private var isAnswering: Bool { question?.takesWords == true }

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
            field(most: most)
            UnderField(
                conversation: conversation, desk: desk, place: place, offers: offers,
                load: loadOffers)
        }
        .padding(.horizontal, Look.margin).padding(.bottom, 12)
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
            Button(act, action: action).buttonStyle(WordButton())
        }
        .font(.servo(13)).padding(.leading, 16).padding(.trailing, 6).frame(height: 24)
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
        .background { FieldGround(corner: 24) }
        .overlay {
            // Waiting for the owner is not work.
            OrbitLight(
                text: conversation.draft,
                isWorking: conversation.isWorking && conversation.asks.isEmpty && need == nil,
                corner: 24)
        }
        .contentShape(.rect(cornerRadius: 24))
        .onTapGesture { place.focus.take() }
        .pointerStyle(.horizontalText)
    }

    private var hint: String {
        if let question, question.takesWords {
            return question.choices.isEmpty ? "Answer" : "Or answer in your own words"
        }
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
                .contentTransition(isStill ? .identity : .symbolEffect(.replace))
        }
        .buttonStyle(SendButton(stops: stops, isQuiet: isEmpty))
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
            conversation.reply(to: question, conversation.draft)
            return
        }
        // What is said into a turn that runs doesn't end what the owner reads further up.
        if !conversation.isWorking || !place.reading.isAway { place.reading.follow() }
        place.reading.sent()
        conversation.send(way)
    }
}

/// The ground of the message field. The system's glass has nothing to show over the solid page: it
/// is nearly as dark, and its rim comes and goes.
struct FieldGround: View {
    let corner: CGFloat

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: corner, style: .circular)
        let rim = Color(nsColor: Look.fieldRim)
        shape.fill(
            LinearGradient(
                colors: [Color(nsColor: Look.fieldTop), Color(nsColor: Look.fieldBottom)],
                startPoint: .top, endPoint: .bottom
            )
        )
        .overlay { shape.subtracting(shape.offset(y: -1)).fill(rim) }
        .overlay { shape.subtracting(shape.offset(y: 1)).fill(Color(nsColor: Look.fieldLit)) }
        // `strokeBorder` loses the half covered row at the bottom.
        .overlay { shape.subtracting(shape.inset(by: 0.75)).fill(rim) }
        .background {
            shape.inset(by: 12).fill(Color(nsColor: Look.fieldShade)).blur(radius: 14)
                .offset(y: 10)
        }
        .accessibilityHidden(true)
    }
}

/// Quiet while there is nothing to send, and red while it stops a turn.
private struct SendButton: ButtonStyle {
    let stops: Bool
    let isQuiet: Bool
    @Environment(\.isEnabled) private var isEnabled
    @State private var isOver = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(stops ? Color.bad : isQuiet ? .dim : .onButton)
            .frame(width: 34, height: 34)
            .background {
                if stops {
                    Circle().fill(Color.bad.opacity(isOver ? 0.32 : 0.22))
                } else if isQuiet {
                    Circle().fill(Color.chip)
                } else {
                    MainGround(shape: .circle, isOver: isOver, isPressed: configuration.isPressed)
                }
            }
            .scaleEffect(configuration.isPressed ? 0.94 : 1)
            .contentShape(.circle)
            .onHover { isOver = $0 }
            .pointerStyle(isEnabled ? .link : .default)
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
            Button(act, action: close).buttonStyle(WordButton())
        }
        .font(.servo(13)).lineSpacing(2)
        .padding(.horizontal, 14).padding(.vertical, 10)
        .background(Color.paper, in: .rect(cornerRadius: 14))
        .accessibilityElement(children: .combine)
    }
}
