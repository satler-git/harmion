package org.harmion.folio

/**
 * Rules the save and leave paths share.
 *
 * Saves send `normalizeBody(text)` but the editor keeps the raw text, so a page
 * with text that only differs by the trailing newline would be written again on
 * every close. These helpers keep the comparison and the draft in one place.
 */

/** Whether the node already stores [text]; a save would write the same body. */
internal fun bodyEqualsPage(text: String, pageBody: String): Boolean =
    FolioDocuments.normalizeBody(text) == pageBody

/**
 * Whether an action that would leave the open editor must wait. A conflict or an
 * in-flight write cannot be flushed by starting another screen: doing so would
 * leave the local body behind with no visible way to save it.
 */
internal fun leaveBlocked(editing: Boolean, finishing: Boolean, externalChange: Boolean): Boolean =
    finishing || (editing && externalChange)

/**
 * The draft to keep after a body write: the normalized body the node saved, but
 * only while the user has not typed past [written] in the meantime.
 */
internal fun draftAfterSave(written: String?, current: String?, savedBody: String): String? =
    if (written != null && current == written) savedBody else current
