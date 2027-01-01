package org.harmion.sdk

import java.time.DateTimeException
import java.time.Duration
import java.time.Instant
import java.time.LocalDate
import java.time.LocalTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.zone.ZoneRules
import java.util.Locale

/** The single kind carried by a Harmion settings Content. */
const val HARMION_SETTINGS_KIND = "harmion-settings"

/** IANA time-zone identifier, e.g. `Asia/Tokyo`. */
const val HARMION_TIMEZONE = "harmion.timezone"

/** Zero-padded local start of the logical day, `00:00`..`11:59`. */
const val HARMION_DAY_START = "harmion.day-start"

/** Template Content ID for generated daily notes. */
const val FOLIO_DAILY_TEMPLATE = "folio.daily-template"

/** Template Content ID for generated new pages. */
const val FOLIO_NEW_PAGE_TEMPLATE = "folio.new-page-template"

/** Default home order key interpreted by Folio. */
const val FOLIO_HOME_SORT = "folio.home-sort"

/** A validated local start of the logical day (`00:00`..`11:59`). */
data class DayStart(val hour: Int, val minute: Int) {
    init {
        require(hour in 0..11) { "day start hour must be 00..11" }
        require(minute in 0..59) { "day start minute must be 00..59" }
    }

    fun format(): String = formatDayStart(this)

    companion object {
        val MIDNIGHT: DayStart = DayStart(0, 0)
    }
}

/** Strictly parse a zero-padded `HH:MM` value (`00:00`..`11:59`). */
fun parseDayStart(value: String): DayStart? {
    if (value.length != 5 || value[2] != ':') return null
    for (index in intArrayOf(0, 1, 3, 4)) {
        if (value[index] < '0' || value[index] > '9') return null
    }
    val hour = (value[0] - '0') * 10 + (value[1] - '0')
    val minute = (value[3] - '0') * 10 + (value[4] - '0')
    if (hour !in 0..11 || minute !in 0..59) return null
    return DayStart(hour, minute)
}

/** Format a start-of-day value as zero-padded `HH:MM`. */
fun formatDayStart(dayStart: DayStart): String =
    "${pad(dayStart.hour, 2)}:${pad(dayStart.minute, 2)}"

/** One attribute of a settings Content candidate, keyed by `namespace.key`. */
data class SettingsAttribute(val key: String, val value: String)

/** One `harmion-settings` Content candidate for deterministic resolution. */
data class SettingsContent(
    val id: String,
    /** UTC Unix microseconds of the latest selected field version. */
    val updatedAt: Long,
    val attributes: List<SettingsAttribute>,
)

/** Settings after key-wise merging over every `harmion-settings` candidate. */
data class ResolvedSettings(
    val timezone: String? = null,
    val dayStart: DayStart? = null,
    val folioDailyTemplate: String? = null,
    val folioNewPageTemplate: String? = null,
    val folioHomeSort: String? = null,
) {
    fun dayStartOrMidnight(): DayStart = dayStart ?: DayStart.MIDNIGHT

    fun resolveTimezone(): ZoneId = resolveTimezone(timezone)
}

/**
 * Merge settings Contents deterministically.
 *
 * Candidates are ordered by `updatedAt` descending, then Content ID ascending.
 * For every known key the first valid non-empty value wins; missing, empty or
 * invalid values fall through to the next candidate independently per key.
 */
fun resolveSettings(contents: List<SettingsContent>): ResolvedSettings {
    val ordered =
        contents.sortedWith(
            compareByDescending<SettingsContent> { it.updatedAt }.thenBy { it.id }
        )
    var timezone: String? = null
    var dayStart: DayStart? = null
    var folioDailyTemplate: String? = null
    var folioNewPageTemplate: String? = null
    var folioHomeSort: String? = null
    for (content in ordered) {
        for (attribute in content.attributes) {
            val value = attribute.value.trim()
            if (value.isEmpty()) continue
            when (attribute.key) {
                HARMION_TIMEZONE ->
                    if (timezone == null && validateTimezone(value)) timezone = value
                HARMION_DAY_START ->
                    if (dayStart == null) parseDayStart(value)?.let { dayStart = it }
                FOLIO_DAILY_TEMPLATE ->
                    if (folioDailyTemplate == null) folioDailyTemplate = value
                FOLIO_NEW_PAGE_TEMPLATE ->
                    if (folioNewPageTemplate == null) folioNewPageTemplate = value
                FOLIO_HOME_SORT ->
                    if (folioHomeSort == null) folioHomeSort = value
            }
        }
    }
    return ResolvedSettings(
        timezone = timezone,
        dayStart = dayStart,
        folioDailyTemplate = folioDailyTemplate,
        folioNewPageTemplate = folioNewPageTemplate,
        folioHomeSort = folioHomeSort,
    )
}

private val availableZoneIdsByLowercase: Map<String, String> by lazy {
    ZoneId.getAvailableZoneIds().associateBy { it.lowercase(Locale.ROOT) }
}

private fun validZoneId(iana: String): ZoneId? {
    if (iana.isEmpty() || iana.trim() != iana) return null
    val canonical =
        availableZoneIdsByLowercase[iana.lowercase(Locale.ROOT)] ?: return null
    return try {
        ZoneId.of(canonical)
    } catch (_: DateTimeException) {
        null
    }
}

/** Whether [iana] is a valid IANA time-zone identifier. */
fun validateTimezone(iana: String): Boolean = validZoneId(iana) != null

/** Use a valid configured IANA zone, else the system local zone, else UTC. */
fun resolveTimezone(iana: String?): ZoneId {
    val configured = iana?.trim()?.let { validZoneId(it) }
    if (configured != null) return configured
    return runCatching { ZoneId.systemDefault() }.getOrDefault(ZoneOffset.UTC)
}

private fun pad(value: Int, width: Int): String = value.toString().padStart(width, '0')

private fun instantFromMicros(micros: Long): Instant =
    Instant.ofEpochSecond(
        Math.floorDiv(micros, 1_000_000L),
        Math.floorMod(micros, 1_000_000L) * 1_000L,
    )

private fun localDateAndTime(instantMicros: Long, zone: ZoneId) =
    instantFromMicros(instantMicros).atZone(zone)

/**
 * The logical date (`YYYY-MM-DD`) of a UTC instant in [zone].
 *
 * The local wall-clock `(hour, minute)` below [dayStart] belongs to the
 * previous calendar date; [dayStart] itself belongs to the new date.
 */
fun logicalDate(instantMicros: Long, zone: ZoneId, dayStart: DayStart): String {
    val local = localDateAndTime(instantMicros, zone)
    val beforeStart =
        local.hour < dayStart.hour ||
            (local.hour == dayStart.hour && local.minute < dayStart.minute)
    val date = local.toLocalDate().let { if (beforeStart) it.minusDays(1) else it }
    return date.toString()
}

/** The local wall-clock `HH:MM` of a UTC instant. */
fun formatLocalHhmm(instantMicros: Long, zone: ZoneId): String {
    val local = localDateAndTime(instantMicros, zone)
    return "${pad(local.hour, 2)}:${pad(local.minute, 2)}"
}

/** The local `YYYY-MM-DD HH:MM:SS` used by Folio's `{now}` template variable. */
fun formatLocalNow(instantMicros: Long, zone: ZoneId): String {
    val local = localDateAndTime(instantMicros, zone)
    val date = local.toLocalDate()
    return "${pad(date.year, 4)}-${pad(date.monthValue, 2)}-${pad(date.dayOfMonth, 2)} " +
        "${pad(local.hour, 2)}:${pad(local.minute, 2)}:${pad(local.second, 2)}"
}

private fun boundaryInstants(
    date: LocalDate,
    rules: ZoneRules,
    dayStart: DayStart,
): List<Instant> {
    val localDateTime = date.atTime(LocalTime.of(dayStart.hour, dayStart.minute))
    val offsets = rules.getValidOffsets(localDateTime)
    if (offsets.isNotEmpty()) {
        return offsets.map { localDateTime.toInstant(it) }.sorted()
    }
    val transition = rules.getTransition(localDateTime) ?: return emptyList()
    return listOf(transition.instant)
}

/**
 * Milliseconds until the next [dayStart] boundary in [zone].
 *
 * The result is always positive. A gap uses the transition instant that ends
 * the gap; a fold considers both occurrences and chooses the next one after
 * [nowMicros]. The result is rounded up to the next whole millisecond.
 */
fun millisUntilNextDayBoundary(
    nowMicros: Long,
    zone: ZoneId,
    dayStart: DayStart,
): Long {
    val now = instantFromMicros(nowMicros)
    val rules = zone.rules
    val localDate = now.atZone(zone).toLocalDate()
    val candidates = mutableListOf<Instant>()
    candidates += boundaryInstants(localDate, rules, dayStart)
    candidates += boundaryInstants(localDate.plusDays(1), rules, dayStart)
    val target =
        candidates.filter { it.isAfter(now) }.minOrNull()
            ?: now.plusSeconds(24 * 60 * 60)
    val duration = Duration.between(now, target)
    val deltaMicros = duration.seconds * 1_000_000L + duration.nano / 1_000L
    if (deltaMicros <= 0L) return 1L
    return ((deltaMicros + 999L) / 1_000L).coerceAtLeast(1L)
}
