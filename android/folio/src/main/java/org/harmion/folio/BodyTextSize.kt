package org.harmion.folio

/** Body text size chosen in settings (android-design §26). */
enum class BodyTextSize(
    val storageKey: String,
    val bodySp: Int,
    val lineSp: Int,
) {
    Small("small", 14, 24),
    Medium("medium", 15, 26),
    Large("large", 17, 29),
}
