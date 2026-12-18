package org.harmion.mote

import java.time.Instant
import java.time.ZoneId

internal data class SnoozePreset(val label: String, val atMicros: Long)

internal fun snoozePresets(
    nowMicros: Long,
    zone: ZoneId = ZoneId.systemDefault(),
): List<SnoozePreset> {
    val today = Instant.ofEpochMilli(nowMicros / 1_000L).atZone(zone).toLocalDate()
    fun morning(days: Long): Long =
        today.plusDays(days).atTime(9, 0).atZone(zone).toInstant().toEpochMilli() * 1_000L
    return listOf(
        SnoozePreset("明日の朝", morning(1)),
        SnoozePreset("3日後の朝", morning(3)),
        SnoozePreset("1週間後の朝", morning(7)),
        SnoozePreset("2週間後の朝", morning(14)),
    )
}

internal fun snoozeWhen(
    atMicros: Long,
    nowMicros: Long,
    zone: ZoneId = ZoneId.systemDefault(),
): String {
    val at = Instant.ofEpochMilli(atMicros / 1_000L).atZone(zone)
    val today = Instant.ofEpochMilli(nowMicros / 1_000L).atZone(zone).toLocalDate()
    val time = at.format(shortTime)
    return when (at.toLocalDate()) {
        today -> "今日 $time"
        today.plusDays(1) -> "明日 $time"
        else -> "${at.monthValue}月${at.dayOfMonth}日 $time"
    }
}
