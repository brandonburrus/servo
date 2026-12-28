import Foundation
import JavaScriptCore
import ServoKit
import Synchronization

/// Colors code with highlight.js, away from the main thread.
nonisolated final class Painter: Sendable {
    static let shared = Painter()

    /// Longer code stays plain, because reading it would take too long.
    static let most = 200_000

    private struct Code: Hashable {
        var text: String
        var language: String
    }

    private let queue = DispatchQueue(label: "servo.painter", qos: .userInitiated)
    private let known = Mutex<(colors: [Code: Colored], order: [Code])>(([:], []))
    /// Only touched on `queue`.
    private nonisolated(unsafe) var engine: JSValue?
    private nonisolated(unsafe) var isLoaded = false

    /// The colors of `text`, when they were made before.
    func colors(of text: String, _ language: String?) -> Colored? {
        guard let language else { return nil }
        return known.withLock { $0.colors[Code(text: text, language: language)] }
    }

    func paint(_ text: String, _ language: String) async {
        guard text.utf8.count <= Painter.most, colors(of: text, language) == nil else { return }
        await withCheckedContinuation { next in
            queue.async { [self] in
                let colored = Colored(html: html(text, language) ?? "")
                known.withLock {
                    let code = Code(text: text, language: language)
                    if $0.colors.updateValue(colored, forKey: code) == nil { $0.order.append(code) }
                    // The oldest are made again when they are looked at.
                    if $0.order.count > 400 {
                        for old in $0.order.prefix(100) { $0.colors[old] = nil }
                        $0.order.removeFirst(100)
                    }
                }
                next.resume()
            }
        }
    }

    private func html(_ text: String, _ language: String) -> String? {
        if !isLoaded {
            isLoaded = true
            guard let context = JSContext(),
                let file = Bundle.module.url(
                    forResource: "highlight", withExtension: "js", subdirectory: "Highlight"),
                let source = try? String(contentsOf: file, encoding: .utf8)
            else { return nil }
            context.evaluateScript(source)
            engine = context.evaluateScript(
                """
                (text, language) => hljs.getLanguage(language)
                    ? hljs.highlight(text, { language, ignoreIllegals: true }).value : null
                """)
        }
        guard let value = engine?.call(withArguments: [text, language]), value.isString else {
            return nil
        }
        return value.toString()
    }
}
