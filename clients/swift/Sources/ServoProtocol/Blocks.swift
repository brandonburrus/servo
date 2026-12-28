extension Servo.Block {
    /// Add what `view.text` brought to the block that it names.
    ///
    /// Text for a part that this block doesn't have is passed over. Only a newer Servo sends
    /// that, and it sends the whole block again when the block is done.
    public mutating func grow(_ text: Servo.ViewText) {
        switch (content, text.part) {
        case (.reply(var it), .markdown):
            it.markdown += text.add
            content = .reply(it)
        case (.thought(var it), .markdown):
            it.markdown += text.add
            content = .thought(it)
        case (.command(var it), .command):
            it.command += text.add
            content = .command(it)
        case (.command(var it), .output):
            it.output?.end += text.add
            content = .command(it)
        case (.shell(var it), .output):
            it.output?.end += text.add
            content = .shell(it)
        default:
            break
        }
    }
}
