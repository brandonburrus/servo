import AppIntents
import CoreSpotlight
import Foundation
import SwiftUI

// The first try had a `main` of its own; this one has Apple's, to tell its part from the signature's.
@main struct ProbeApp: App {
  init() { probeStart() }
  var body: some Scene { WindowGroup { Text("Probe") } }
}

func note(_ text: String) {
  let line = text + "\n"
  let path = "/tmp/probe.log"
  if let file = FileHandle(forWritingAtPath: path) {
    file.seekToEndOfFile(); file.write(line.data(using: .utf8)!); try? file.close()
  } else { try? line.write(toFile: path, atomically: true, encoding: .utf8) }
}

struct StartProbe: AppIntent {
  static let title: LocalizedStringResource = "Start a Probe Session"
  @Parameter(title: "Message") var message: String?
  func perform() async throws -> some IntentResult & ReturnsValue<String> {
    let begun = Date()
    note("performs \(message ?? "nothing")")
    if FileManager.default.fileExists(atPath: "/tmp/probe-long") {
      for n in 1...9 { try await Task.sleep(for: .seconds(10)); note("still there after \(n * 10)") }
    }
    note("done after \(Int(Date().timeIntervalSince(begun)))")
    return .result(value: "Reply of the probe")
  }
}

struct ProbeShortcuts: AppShortcutsProvider {
  static var appShortcuts: [AppShortcut] {
    AppShortcut(intent: StartProbe(), phrases: ["Start a session in \(.applicationName)"], shortTitle: "Start Probe", systemImageName: "gear")
  }
}

@MainActor func probeStart() {
  note("started")
  ProbeShortcuts.updateAppShortcutParameters()
  let about = CSSearchableItemAttributeSet(contentType: .text)
  about.title = "Zanzibar rate limiter"
  about.contentDescription = "Session in Probe"
  let item = CSSearchableItem(uniqueIdentifier: "one", domainIdentifier: "sessions", attributeSet: about)
  CSSearchableIndex.default().indexSearchableItems([item]) { error in
    note("indexed: \(error.map { "\($0)" } ?? "yes")")
    let query = CSSearchQuery(queryString: "title == \"*Zanzibar*\"c", queryContext: nil)
    query.foundItemsHandler = { note("finds \($0.map(\.uniqueIdentifier))") }
    query.completionHandler = { note("searched: \($0.map { "\($0)" } ?? "yes")") }
    query.start()
    kept = query
  }
}
nonisolated(unsafe) var kept: CSSearchQuery?
