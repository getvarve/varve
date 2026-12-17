import AppKit
import OSLog
import SwiftUI
import VarveKit

/// The SQL text of a query editor: a monospaced text view without smart quotes or other
/// substitutions, with line numbers, the syntax colours of the connection's SQL dialect, keyword
/// completion, and the error of the last run underlined. Colours and completion come from the
/// core (`sql_highlight`, `sql_complete`), a port of the Tauri editor's CodeMirror lang-sql.
struct SQLEditor: NSViewRepresentable {
    @Bindable var model: QueryEditorModel
    /// The engine whose SQL dialect colours the text; nil (no connection yet) or Redis draws it plain.
    let engine: Engine?

    func makeCoordinator() -> Coordinator {
        Coordinator(model: model)
    }

    func makeNSView(context: Context) -> NSScrollView {
        // TextKit 1: the line number ruler reads the layout manager's line fragments.
        let storage = NSTextStorage()
        let layout = NSLayoutManager()
        storage.addLayoutManager(layout)
        let container = NSTextContainer(size: NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude))
        container.widthTracksTextView = true
        layout.addTextContainer(container)
        let textView = SQLTextView(frame: .zero, textContainer: container)
        textView.minSize = .zero
        textView.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.autoresizingMask = [.width]

        let scrollView = NSScrollView()
        scrollView.borderType = .noBorder
        scrollView.drawsBackground = false
        scrollView.hasVerticalScroller = true
        scrollView.documentView = textView

        let coordinator = context.coordinator
        textView.delegate = coordinator
        textView.requestCompletion = { [weak coordinator, weak textView] in
            guard let coordinator, let textView else { return }
            coordinator.requestCompletion(in: textView, explicit: true)
        }
        textView.completionList.onAccept = { [weak textView] word, range in
            textView?.accept(word, replacing: range)
        }
        NotificationCenter.default.addObserver(
            coordinator, selector: #selector(Coordinator.scrolled(_:)),
            name: NSView.boundsDidChangeNotification, object: scrollView.contentView)
        scrollView.contentView.postsBoundsChangedNotifications = true
        coordinator.textView = textView
        textView.isRichText = false
        textView.importsGraphics = false
        textView.allowsUndo = true
        textView.usesFindBar = true
        textView.isIncrementalSearchingEnabled = true
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.isAutomaticSpellingCorrectionEnabled = false
        textView.isContinuousSpellCheckingEnabled = false
        textView.isGrammarCheckingEnabled = false
        textView.isAutomaticLinkDetectionEnabled = false
        textView.smartInsertDeleteEnabled = false
        textView.font = Self.font
        textView.typingAttributes = Self.plain
        textView.textContainerInset = NSSize(width: 6, height: 10)
        textView.drawsBackground = false
        textView.setAccessibilityLabel("SQL")
        textView.string = model.text

        let ruler = LineNumberRuler(textView: textView, scrollView: scrollView)
        scrollView.verticalRulerView = ruler
        scrollView.hasVerticalRuler = true
        scrollView.rulersVisible = true
        coordinator.ruler = ruler
        ruler.textDidChange()

        coordinator.engine = engine
        coordinator.appliedReplacement = model.replacement?.id
        coordinator.applyMark(model.mark, to: textView)
        coordinator.highlight(textView)
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        guard let textView = scrollView.documentView as? SQLTextView else { return }
        let coordinator = context.coordinator
        coordinator.model = model
        var changed = false
        // A text set from outside goes in as one change the user can undo.
        if let replacement = model.replacement, replacement.id != coordinator.appliedReplacement {
            coordinator.appliedReplacement = replacement.id
            if textView.string != replacement.text {
                let whole = NSRange(location: 0, length: (textView.string as NSString).length)
                if textView.shouldChangeText(in: whole, replacementString: replacement.text) {
                    textView.replaceCharacters(in: whole, with: replacement.text)
                    textView.didChangeText()
                    textView.setSelectedRange(NSRange(location: (replacement.text as NSString).length, length: 0))
                }
            }
        }
        if textView.string != model.text {
            textView.string = model.text
            changed = true
        }
        if coordinator.engine != engine {
            coordinator.engine = engine
            changed = true
        }
        if changed {
            coordinator.ruler?.textDidChange()
            coordinator.highlight(textView)
        }
        if coordinator.shownMark != model.mark {
            coordinator.applyMark(model.mark, to: textView)
        }
    }

    static let font = NSFont.monospacedSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)
    static let italicFont = NSFontManager.shared.convert(font, toHaveTrait: .italicFontMask)
    /// The attributes of text without a syntax colour, and of what is typed until it is coloured.
    static let plain: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: NSColor.textColor]

    final class Coordinator: NSObject, NSTextViewDelegate {
        var model: QueryEditorModel
        var engine: Engine?
        var appliedReplacement: UUID?
        weak var ruler: LineNumberRuler?
        weak var textView: SQLTextView?
        private(set) var shownMark: ErrorMark?
        private var highlightTask: Task<Void, Never>?
        private var completionTask: Task<Void, Never>?
        /// The change being made is one word character typed by the user: as in CodeMirror,
        /// that opens the completion.
        private var typedWordCharacter = false
        /// Between `shouldChangeTextIn` and `textDidChange`: the selection moves with the edit.
        private var editing = false
        private static let log = Logger(subsystem: "com.getvarve.desktop", category: "sql-editor")

        init(model: QueryEditorModel) {
            self.model = model
        }

        func textView(
            _ textView: NSTextView,
            shouldChangeTextIn affectedCharRange: NSRange,
            replacementString: String?
        ) -> Bool {
            let completing = (textView as? SQLTextView)?.insertingCompletion ?? false
            typedWordCharacter = !completing && replacementString.map(Self.isOneWordCharacter) == true
            editing = true
            // New text starts plain; the next colouring gives it its colour.
            textView.typingAttributes = SQLEditor.plain
            return true
        }

        func textDidChange(_ notification: Notification) {
            guard let textView = notification.object as? SQLTextView else { return }
            if model.text != textView.string {
                model.text = textView.string
            }
            ruler?.textDidChange()
            highlight(textView)
            editing = false
            // As in CodeMirror: a typed letter opens the list, and an open list follows every
            // change (a deleted letter too) until it has nothing left to offer.
            let completing = textView.insertingCompletion
            if !completing && (typedWordCharacter || textView.completionList.isShown) {
                requestCompletion(in: textView, explicit: false)
            } else {
                completionTask?.cancel()
                textView.completionList.close()
            }
            typedWordCharacter = false
        }

        /// A scrolled editor closes the list, which would no longer sit at the cursor.
        @objc func scrolled(_ notification: Notification) {
            textView?.completionList.close()
        }

        func textViewDidChangeSelection(_ notification: Notification) {
            guard let textView = notification.object as? NSTextView else { return }
            let range = textView.selectedRange()
            if model.selection != range {
                model.selection = range
            }
            ruler?.needsDisplay = true
            // The cursor left the word being completed (a click, an arrow key, a selection).
            if !editing, let list = (textView as? SQLTextView)?.completionList, let shown = list.completion,
               !Self.isInWord(range, from: shown.from, of: textView.string as NSString) {
                completionTask?.cancel()
                list.close()
            }
        }

        /// Colours the text in the dialect of the engine; once the core answers, and only if
        /// the text is still the text it coloured.
        func highlight(_ textView: NSTextView) {
            highlightTask?.cancel()
            guard let engine, engine != .redis else {
                paint([], in: textView)
                return
            }
            let text = textView.string
            highlightTask = Task { [weak self, weak textView] in
                do {
                    let spans = try await Core.sqlHighlight(engine: engine, text: text)
                    guard !Task.isCancelled, let self, let textView, textView.string == text else { return }
                    self.paint(spans, in: textView)
                } catch {
                    Self.log.error("Colouring the SQL failed: \(error.localizedDescription, privacy: .public)")
                }
            }
        }

        private func paint(_ spans: [SyntaxSpan], in textView: NSTextView) {
            guard let storage = textView.textStorage else { return }
            let length = storage.length
            storage.beginEditing()
            storage.addAttributes(SQLEditor.plain, range: NSRange(location: 0, length: length))
            for span in spans where NSMaxRange(span.range) <= length {
                storage.addAttribute(.foregroundColor, value: SyntaxColors.color(span.style), range: span.range)
                if span.style == .comment {
                    storage.addAttribute(.font, value: SQLEditor.italicFont, range: span.range)
                }
            }
            storage.endEditing()
        }

        /// Asks the core for the keywords at the cursor and shows them in the completion list. `explicit` is the user's own request (Escape, F5), which also lists every word
        /// when nothing is typed.
        func requestCompletion(in textView: SQLTextView, explicit: Bool) {
            completionTask?.cancel()
            guard let engine, engine != .redis else { return }
            let text = textView.string
            let cursor = textView.selectedRange()
            guard cursor.length == 0 else { return }
            completionTask = Task { [weak textView] in
                do {
                    let completion = try await Core.sqlComplete(
                        engine: engine, text: text, cursor: cursor.location, explicit: explicit)
                    guard !Task.isCancelled, let textView, textView.string == text,
                          textView.selectedRange() == cursor
                    else { return }
                    if let completion {
                        textView.completionList.show(completion, in: textView)
                    } else {
                        textView.completionList.close()
                    }
                } catch {
                    Self.log.error("Completing the SQL failed: \(error.localizedDescription, privacy: .public)")
                }
            }
        }

        /// Whether `range` is a cursor in the word that starts at `from`: after it, with only
        /// word characters in between.
        private static func isInWord(_ range: NSRange, from: Int, of text: NSString) -> Bool {
            guard range.length == 0, range.location >= from, range.location <= text.length else { return false }
            return text.substring(with: NSRange(location: from, length: range.location - from)).allSatisfy {
                $0 == "_" || ($0.isASCII && ($0.isLetter || $0.isNumber))
            }
        }

        private static func isOneWordCharacter(_ text: String) -> Bool {
            guard text.unicodeScalars.count == 1, let scalar = text.unicodeScalars.first else { return false }
            return scalar == "_" || (scalar.isASCII && CharacterSet.alphanumerics.contains(scalar))
        }

        /// Underlines the error range in red and scrolls it into view; nil removes the mark.
        func applyMark(_ mark: ErrorMark?, to textView: NSTextView) {
            shownMark = mark
            guard let storage = textView.textStorage else { return }
            let whole = NSRange(location: 0, length: storage.length)
            storage.beginEditing()
            storage.removeAttribute(.underlineStyle, range: whole)
            storage.removeAttribute(.underlineColor, range: whole)
            storage.removeAttribute(.backgroundColor, range: whole)
            if let mark, NSMaxRange(mark.range) <= storage.length, mark.range.length > 0 {
                storage.addAttributes([
                    .underlineStyle: NSUnderlineStyle.thick.rawValue,
                    .underlineColor: NSColor.systemRed,
                    .backgroundColor: NSColor.systemRed.withAlphaComponent(0.15),
                ], range: mark.range)
            }
            storage.endEditing()
            if let mark, NSMaxRange(mark.range) <= storage.length {
                textView.scrollRangeToVisible(mark.range)
            }
        }
    }
}

/// The syntax colours of the Tauri editor (`--code-*` in packages/ui/src/styles/tokens.css), for
/// light and dark appearance.
enum SyntaxColors {
    static let keyword = dynamic(light: 0x5B4BE0, dark: 0xB3A9FF)
    static let string = dynamic(light: 0x1F7A4C, dark: 0x5FCB93)
    static let number = dynamic(light: 0x9A5B00, dark: 0xF0B865)
    static let comment = dynamic(light: 0x6A7180, dark: 0x7A8190)
    static let gutter = dynamic(light: 0x6A7180, dark: 0x5C6270)

    static func color(_ style: SyntaxStyle) -> NSColor {
        switch style {
        case .keyword: keyword
        case .string: string
        case .number: number
        case .comment: comment
        }
    }

    private static func dynamic(light: UInt32, dark: UInt32) -> NSColor {
        NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            return rgb(isDark ? dark : light)
        }
    }

    private static func rgb(_ hex: UInt32) -> NSColor {
        NSColor(
            srgbRed: CGFloat((hex >> 16) & 0xFF) / 255,
            green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255,
            alpha: 1
        )
    }
}

/// The editor's text view. While the keyword list is open it takes the list's keys: the arrows
/// and page keys choose, Return and Tab accept, Escape closes.
final class SQLTextView: NSTextView {
    /// Asks for an explicit completion (Escape or F5 with no list open).
    var requestCompletion: (() -> Void)?
    let completionList = CompletionList()
    /// True while an accepted word goes into the text: that is no typing of the user.
    private(set) var insertingCompletion = false

    /// Puts an accepted word in place of the text it completes, as one change the user can undo.
    func accept(_ word: String, replacing range: NSRange) {
        insertingCompletion = true
        defer { insertingCompletion = false }
        insertText(word, replacementRange: range)
    }

    /// The system's completion keys (Escape, F5) ask the core for an explicit completion.
    override func complete(_ sender: Any?) {
        requestCompletion?()
    }

    override func doCommand(by selector: Selector) {
        if completionList.isShown {
            switch selector {
            case #selector(moveUp(_:)):
                completionList.move(by: -1)
                return
            case #selector(moveDown(_:)):
                completionList.move(by: 1)
                return
            case #selector(pageUp(_:)), #selector(scrollPageUp(_:)):
                completionList.movePage(down: false)
                return
            case #selector(pageDown(_:)), #selector(scrollPageDown(_:)):
                completionList.movePage(down: true)
                return
            case #selector(insertNewline(_:)), #selector(insertTab(_:)):
                completionList.accept()
                return
            case #selector(cancelOperation(_:)), #selector(complete(_:)):
                completionList.close()
                return
            default:
                break
            }
        }
        super.doCommand(by: selector)
    }

    override func resignFirstResponder() -> Bool {
        let resigned = super.resignFirstResponder()
        if resigned {
            completionList.close()
        }
        return resigned
    }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        if newWindow == nil {
            completionList.close()
        }
        super.viewWillMove(toWindow: newWindow)
    }
}

/// Line numbers beside the editor, the current line's in the text colour.
final class LineNumberRuler: NSRulerView {
    private weak var textView: NSTextView?
    /// Where each line starts, in UTF-16 offsets; a text that ends in a line break has an empty
    /// last line.
    private var lineStarts: [Int] = [0]
    private let font = NSFont.monospacedDigitSystemFont(ofSize: NSFont.smallSystemFontSize, weight: .regular)

    init(textView: NSTextView, scrollView: NSScrollView) {
        self.textView = textView
        super.init(scrollView: scrollView, orientation: .verticalRuler)
        clientView = textView
        NotificationCenter.default.addObserver(
            self, selector: #selector(boundsDidChange),
            name: NSView.boundsDidChangeNotification, object: scrollView.contentView)
        scrollView.contentView.postsBoundsChangedNotifications = true
    }

    @available(*, unavailable)
    required init(coder: NSCoder) {
        fatalError("not used from a nib")
    }

    override var isFlipped: Bool {
        true
    }

    @objc private func boundsDidChange() {
        needsDisplay = true
    }

    /// Counts the lines again and makes room for the widest number.
    func textDidChange() {
        guard let textView else { return }
        let string = textView.string as NSString
        var starts = [0]
        var location = 0
        while location < string.length {
            location = NSMaxRange(string.paragraphRange(for: NSRange(location: location, length: 0)))
            if location < string.length {
                starts.append(location)
            }
        }
        if string.length > 0, let last = string.substring(from: string.length - 1).unicodeScalars.first,
           CharacterSet.newlines.contains(last) {
            starts.append(string.length)
        }
        lineStarts = starts
        let digits = max(2, String(starts.count).count)
        let width = ("8" as NSString).size(withAttributes: [.font: font]).width * CGFloat(digits)
        let thickness = ceil(width + 16)
        if ruleThickness != thickness {
            ruleThickness = thickness
        }
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        NSColor.separatorColor.setFill()
        NSRect(x: bounds.maxX - 1, y: dirtyRect.minY, width: 1, height: dirtyRect.height).fill()
        drawHashMarksAndLabels(in: dirtyRect)
    }

    override func drawHashMarksAndLabels(in rect: NSRect) {
        guard let textView, let layout = textView.layoutManager, let container = textView.textContainer else { return }
        let length = (textView.string as NSString).length
        let visibleGlyphs = layout.glyphRange(forBoundingRect: textView.visibleRect, in: container)
        let visible = layout.characterRange(forGlyphRange: visibleGlyphs, actualGlyphRange: nil)
        let cursor = textView.selectedRange().location
        let currentLine = line(containing: cursor)
        let origin = textView.textContainerOrigin
        var index = line(containing: visible.location)
        while index < lineStarts.count, lineStarts[index] <= NSMaxRange(visible) {
            let start = lineStarts[index]
            let fragment: NSRect
            if start < length {
                fragment = layout.lineFragmentRect(forGlyphAt: layout.glyphIndexForCharacter(at: start), effectiveRange: nil)
            } else {
                fragment = layout.extraLineFragmentRect
            }
            let lineHeight = fragment.height > 0 ? fragment.height : layout.defaultLineHeight(for: SQLEditor.font)
            let top = convert(NSPoint(x: 0, y: fragment.minY + origin.y), from: textView).y
            let attributes: [NSAttributedString.Key: Any] = [
                .font: font,
                .foregroundColor: index == currentLine ? NSColor.labelColor : SyntaxColors.gutter,
            ]
            let label = String(index + 1) as NSString
            let size = label.size(withAttributes: attributes)
            label.draw(
                at: NSPoint(x: ruleThickness - 8 - size.width, y: top + (lineHeight - size.height) / 2),
                withAttributes: attributes)
            index += 1
        }
    }

    /// The line (from 0) that holds the offset.
    private func line(containing offset: Int) -> Int {
        var low = 0
        var high = lineStarts.count - 1
        while low < high {
            let middle = (low + high + 1) / 2
            if lineStarts[middle] <= offset {
                low = middle
            } else {
                high = middle - 1
            }
        }
        return low
    }
}
