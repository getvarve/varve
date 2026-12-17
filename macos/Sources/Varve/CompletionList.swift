import AppKit
import VarveKit

/// The keyword list at the cursor of the SQL editor, as CodeMirror's completion tooltip: a small
/// panel under the cursor that never takes the keyboard. The text view keeps typing and hands the
/// list its arrow keys, Return, Tab and Escape (see `SQLTextView.doCommand(by:)`); the first word
/// is chosen when the list opens.
///
/// Not `NSTextView.complete(_:)`: the system list runs a modal event loop on the main thread for
/// as long as it is open, which would stop every other piece of the app (results, events) while
/// the user types.
final class CompletionList: NSObject, NSTableViewDataSource, NSTableViewDelegate {
    /// Called with the chosen word and the text it replaces when the user accepts it.
    var onAccept: ((String, NSRange) -> Void)?

    private(set) var completion: SQLCompletion?
    private let panel: NSPanel
    private let table = NSTableView()
    private let scrollView = NSScrollView()
    private let rowHeight: CGFloat = 20
    private let visibleRows = 10
    private let font = NSFont.monospacedSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)

    var isShown: Bool {
        panel.isVisible
    }

    override init() {
        panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 200, height: 100),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: true
        )
        super.init()
        panel.isFloatingPanel = true
        panel.becomesKeyOnlyIfNeeded = true
        panel.hidesOnDeactivate = true
        panel.hasShadow = true
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.setAccessibilityLabel("Completions")

        let background = NSVisualEffectView()
        background.material = .menu
        background.state = .active
        background.wantsLayer = true
        background.layer?.cornerRadius = 8
        background.layer?.masksToBounds = true

        let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("word"))
        table.addTableColumn(column)
        table.headerView = nil
        table.rowHeight = rowHeight
        table.intercellSpacing = .zero
        table.backgroundColor = .clear
        table.style = .plain
        table.selectionHighlightStyle = .regular
        table.refusesFirstResponder = true
        table.dataSource = self
        table.delegate = self
        table.target = self
        table.action = #selector(clicked)
        table.setAccessibilityLabel("Completions")

        scrollView.documentView = table
        scrollView.drawsBackground = false
        scrollView.hasVerticalScroller = true
        scrollView.autohidesScrollers = true
        scrollView.contentInsets = NSEdgeInsets(top: 4, left: 0, bottom: 4, right: 0)
        scrollView.automaticallyAdjustsContentInsets = false

        background.addSubview(scrollView)
        scrollView.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            scrollView.leadingAnchor.constraint(equalTo: background.leadingAnchor),
            scrollView.trailingAnchor.constraint(equalTo: background.trailingAnchor),
            scrollView.topAnchor.constraint(equalTo: background.topAnchor),
            scrollView.bottomAnchor.constraint(equalTo: background.bottomAnchor),
        ])
        panel.contentView = background
    }

    /// Shows `completion`'s words under the text that they replace, the first one chosen.
    func show(_ completion: SQLCompletion, in textView: NSTextView) {
        guard let window = textView.window, !completion.words.isEmpty else {
            close()
            return
        }
        self.completion = completion
        table.reloadData()
        table.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
        table.scrollRowToVisible(0)

        let widest = completion.words.prefix(200).map { ($0 as NSString).size(withAttributes: [.font: font]).width }
            .max() ?? 100
        let width = min(max(widest + 40, 160), 380)
        let height = CGFloat(min(completion.words.count, visibleRows)) * rowHeight + 8
        // Under the start of the replaced word; above it when there is no room below.
        let anchor = textView.firstRect(forCharacterRange: completion.range, actualRange: nil)
        var origin = NSPoint(x: anchor.minX - 8, y: anchor.minY - height - 2)
        if let screen = window.screen?.visibleFrame, origin.y < screen.minY {
            origin.y = anchor.maxY + 2
        }
        panel.setFrame(NSRect(origin: origin, size: NSSize(width: width, height: height)), display: true)
        if panel.parent == nil {
            window.addChildWindow(panel, ordered: .above)
        }
        panel.orderFront(nil)
        NSAccessibility.post(element: panel, notification: .created)
    }

    func close() {
        completion = nil
        guard panel.isVisible else { return }
        panel.parent?.removeChildWindow(panel)
        panel.orderOut(nil)
    }

    /// Moves the choice by `rows` (negative is up), within the list.
    func move(by rows: Int) {
        guard let count = completion?.words.count, count > 0 else { return }
        let row = min(max(table.selectedRow + rows, 0), count - 1)
        table.selectRowIndexes(IndexSet(integer: row), byExtendingSelection: false)
        table.scrollRowToVisible(row)
    }

    func movePage(down: Bool) {
        move(by: down ? visibleRows - 1 : -(visibleRows - 1))
    }

    /// Accepts the chosen word.
    func accept() {
        guard let completion, completion.words.indices.contains(table.selectedRow) else { return }
        let word = completion.words[table.selectedRow]
        close()
        onAccept?(word, completion.range)
    }

    @objc private func clicked() {
        guard table.clickedRow >= 0 else { return }
        table.selectRowIndexes(IndexSet(integer: table.clickedRow), byExtendingSelection: false)
        accept()
    }

    // MARK: Table

    /// Rows drawn as chosen in the accent colour: the list never has the keyboard, so the
    /// table would otherwise show its choice in the grey of an inactive selection.
    private final class RowView: NSTableRowView {
        override var isEmphasized: Bool {
            get { true }
            set {}
        }
    }

    func tableView(_ tableView: NSTableView, rowViewForRow row: Int) -> NSTableRowView? {
        RowView()
    }

    func numberOfRows(in tableView: NSTableView) -> Int {
        completion?.words.count ?? 0
    }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        let identifier = NSUserInterfaceItemIdentifier("cell")
        let cell = tableView.makeView(withIdentifier: identifier, owner: nil) as? NSTableCellView ?? {
            let cell = NSTableCellView()
            cell.identifier = identifier
            let label = NSTextField(labelWithString: "")
            label.font = font
            label.lineBreakMode = .byTruncatingTail
            label.translatesAutoresizingMaskIntoConstraints = false
            cell.addSubview(label)
            cell.textField = label
            NSLayoutConstraint.activate([
                label.leadingAnchor.constraint(equalTo: cell.leadingAnchor, constant: 10),
                label.trailingAnchor.constraint(equalTo: cell.trailingAnchor, constant: -10),
                label.centerYAnchor.constraint(equalTo: cell.centerYAnchor),
            ])
            return cell
        }()
        cell.textField?.stringValue = completion?.words[row] ?? ""
        return cell
    }
}
