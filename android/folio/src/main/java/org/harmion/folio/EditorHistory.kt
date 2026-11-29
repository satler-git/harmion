package org.harmion.folio

/** A document body and an absolute cursor position in it. */
data class EditorSnapshot(
    val body: String,
    val selection: Int = 0,
)

/**
 * Document-wide undo for the editor. Typing coalesces into one step while the
 * user keeps going; toolbar actions and table edits pass [coalesce] = false so
 * each becomes its own step. The redo stack is cleared by a new edit.
 */
class EditorHistory(
    private val maxEntries: Int = 100,
    private val coalesceMs: Long = 900L,
) {
    private val undoStack = ArrayDeque<EditorSnapshot>()
    private val redoStack = ArrayDeque<EditorSnapshot>()
    private var lastRecordAt = 0L

    val canUndo: Boolean get() = undoStack.isNotEmpty()
    val canRedo: Boolean get() = redoStack.isNotEmpty()

    /**
     * Records the state before an edit. Returns true when a new undo entry was
     * pushed. A rapid burst of typing keeps the first state of the burst.
     */
    fun record(
        before: EditorSnapshot,
        coalesce: Boolean = true,
        now: Long = System.currentTimeMillis(),
    ): Boolean {
        val previous = undoStack.lastOrNull()
        val sameAsTop = previous != null && previous.body == before.body
        val merge = coalesce && previous != null && now - lastRecordAt <= coalesceMs
        lastRecordAt = if (coalesce) now else 0L
        redoStack.clear()
        if (sameAsTop || merge) return false
        undoStack.addLast(before)
        while (undoStack.size > maxEntries) undoStack.removeFirst()
        return true
    }

    /** Returns the state to restore, pushing [current] onto the redo stack. */
    fun undo(current: EditorSnapshot): EditorSnapshot? {
        val previous = undoStack.removeLastOrNull() ?: return null
        redoStack.addLast(current)
        lastRecordAt = 0L
        return previous
    }

    fun redo(current: EditorSnapshot): EditorSnapshot? {
        val next = redoStack.removeLastOrNull() ?: return null
        undoStack.addLast(current)
        lastRecordAt = 0L
        return next
    }

    fun clear() {
        undoStack.clear()
        redoStack.clear()
        lastRecordAt = 0L
    }
}
