package org.harmion.mote

import android.app.AlarmManager
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.edit
import java.security.MessageDigest

internal const val EXTRA_CAPTURE_ID = "org.harmion.mote.extra.CAPTURE_ID"
internal const val EXTRA_SNOOZE_UNTIL = "org.harmion.mote.extra.SNOOZE_UNTIL"
internal const val EXTRA_SNOOZE_PREVIEW = "org.harmion.mote.extra.SNOOZE_PREVIEW"
private const val CHANNEL_ID = "snooze"
private const val PREFS = "mote-snoozes"
private const val KEY_ANNOUNCED = "announced"
private const val KEY_SCHEDULED = "scheduled"
private const val KEY_PENDING = "pending"
private const val ALARM_ACTION = "org.harmion.mote.action.SNOOZE"

/** One future snooze reminder as persisted in the pending snapshot. */
internal data class SnoozeAlarm(
    val id: String,
    val untilMicros: Long,
    val preview: String,
) {
    val key: String get() = "$id|$untilMicros|$preview"
}

/** The minimal alarm work needed to reconcile the stored snapshot with a capture list. */
internal data class SnoozeSyncPlan(
    val schedule: List<SnoozeAlarm>,
    val cancel: Set<String>,
    val scheduledIds: Set<String>,
    val pending: Set<String>,
)

internal fun parseSnoozeAlarm(entry: String): SnoozeAlarm? {
    val parts = entry.split('|', limit = 3)
    if (parts.size < 2) return null
    val id = parts[0]
    val until = parts[1].toLongOrNull() ?: return null
    return SnoozeAlarm(id, until, parts.getOrElse(2) { "" })
}

/**
 * Diffs the previous scheduled snapshot against the current captures so only
 * new reminders, changed deadlines/previews and removed ids touch the alarm
 * manager (L-2). An unrelated capture update schedules nothing.
 */
internal fun planSnoozeSync(
    captures: List<Capture>,
    previousPending: Set<String>,
    nowMicros: Long,
    previousScheduled: Set<String> = emptySet(),
): SnoozeSyncPlan {
    val planned = LinkedHashMap<String, SnoozeAlarm>()
    for (capture in captures) {
        if (capture.archived) continue
        val until = capture.snoozedUntilMicros ?: continue
        if (until <= nowMicros) continue
        planned[capture.id] = SnoozeAlarm(capture.id, until, previewOf(capture.body))
    }
    val previous = LinkedHashMap<String, SnoozeAlarm>()
    for (entry in previousPending) {
        val alarm = parseSnoozeAlarm(entry) ?: continue
        previous[alarm.id] = alarm
    }
    val schedule = planned.values.filter { alarm -> previous[alarm.id]?.key != alarm.key }
    val cancel =
        (previous.keys + previousScheduled)
            .filterTo(LinkedHashSet()) { it !in planned }
    val pending = planned.values.mapTo(HashSet()) { it.key }
    return SnoozeSyncPlan(
        schedule = schedule,
        cancel = cancel,
        scheduledIds = planned.keys.toSet(),
        pending = pending,
    )
}

/**
 * Per-device snooze reminders. The capture attribute is the source of truth;
 * the alarm and the announced set only decide when this device speaks.
 */
internal object MoteSnoozes {
    /**
     * Forget every alarm and announcement when the app switches to another
     * principal or node. The old identity's reservations must not fire.
     */
    fun reset(context: Context) {
        val prefs = prefs(context)
        val scheduled = prefs.getStringSet(KEY_SCHEDULED, emptySet()).orEmpty()
        for (id in scheduled) cancel(context, id)
        prefs.edit {
            remove(KEY_SCHEDULED)
            remove(KEY_PENDING)
            remove(KEY_ANNOUNCED)
        }
    }

    /**
     * Reconcile alarms and announcements with a fresh snapshot. Called for the
     * cache and every live update, so a cleared or archived snooze cannot fire.
     */
    fun sync(context: Context, captures: List<Capture>, nowMicros: Long = currentMicros()) {
        val prefs = prefs(context)
        val valid = captures
            .filter { !it.archived && it.snoozedUntilMicros != null }
            .mapTo(HashSet()) { "${it.id}:${it.snoozedUntilMicros}" }
        val announced = prefs.getStringSet(KEY_ANNOUNCED, emptySet()).orEmpty()
        val pruned = announced.filterTo(HashSet()) { it in valid }
        if (pruned != announced) prefs.edit { putStringSet(KEY_ANNOUNCED, pruned) }

        val scheduled = prefs.getStringSet(KEY_SCHEDULED, emptySet()).orEmpty()
        val pending = prefs.getStringSet(KEY_PENDING, emptySet()).orEmpty()
        val plan =
            planSnoozeSync(
                captures = captures,
                previousPending = pending,
                nowMicros = nowMicros,
                previousScheduled = scheduled,
            )
        for (id in plan.cancel) cancel(context, id)
        for (alarm in plan.schedule) {
            schedule(context, alarm.id, alarm.untilMicros, alarm.preview)
        }
        if (scheduled != plan.scheduledIds) prefs.edit { putStringSet(KEY_SCHEDULED, plan.scheduledIds) }
        if (pending != plan.pending) prefs.edit { putStringSet(KEY_PENDING, plan.pending) }

        for (capture in captures) {
            val until = capture.snoozedUntilMicros ?: continue
            if (!capture.archived && until <= nowMicros) {
                announce(context, capture.id, until, previewOf(capture.body))
            }
        }
    }

    /**
     * Re-arm reminders after a reboot. The alarm manager forgets everything at
     * boot; the last snapshot's pending pairs are enough to schedule and to
     * announce what crossed its deadline while the device was off.
     */
    fun restore(context: Context) {
        val pending = prefs(context).getStringSet(KEY_PENDING, emptySet()).orEmpty()
        val now = currentMicros()
        for (entry in pending) {
            val alarm = parseSnoozeAlarm(entry) ?: continue
            if (alarm.untilMicros > now) {
                schedule(context, alarm.id, alarm.untilMicros, alarm.preview)
            } else {
                announce(context, alarm.id, alarm.untilMicros, alarm.preview)
            }
        }
    }

    /** Post one reminder and remember the pair, even if notifications are off. */
    fun announce(context: Context, id: String, untilMicros: Long, preview: String) {
        val prefs = prefs(context)
        val announced = prefs.getStringSet(KEY_ANNOUNCED, emptySet()).orEmpty()
        val key = "$id:$untilMicros"
        if (key in announced) return
        ensureChannel(context)
        val open = Intent(context, MainActivity::class.java)
            .setData(snoozeUri(id))
            .putExtra(EXTRA_CAPTURE_ID, id)
            .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        val content = PendingIntent.getActivity(
            context,
            requestCode(id),
            open,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val text = preview.ifBlank { "スヌーズが戻りました" }
        val notification = NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_mote_notification)
            .setContentTitle("Mote")
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setContentIntent(content)
            .setAutoCancel(true)
            .setCategory(NotificationCompat.CATEGORY_REMINDER)
            .setPriority(NotificationCompat.PRIORITY_DEFAULT)
            .build()
        if (NotificationManagerCompat.from(context).areNotificationsEnabled()) {
            try {
                // The capture id tags the notification, so two ids can never
                // collide through the folded request code.
                NotificationManagerCompat.from(context).notify(id, requestCode(id), notification)
            } catch (_: SecurityException) {
                // The permission can be revoked between the check and the call.
            }
        }
        prefs.edit { putStringSet(KEY_ANNOUNCED, announced + key) }
    }

    fun ensureChannel(context: Context) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        if (manager.getNotificationChannel(CHANNEL_ID) != null) return
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_ID, "スヌーズ", NotificationManager.IMPORTANCE_DEFAULT),
        )
    }

    private fun schedule(context: Context, id: String, until: Long, preview: String) {
        val manager = context.getSystemService(AlarmManager::class.java) ?: return
        val pending = PendingIntent.getBroadcast(
            context,
            requestCode(id),
            alarmIntent(context, id, until, preview),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val at = until / 1_000L
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && !manager.canScheduleExactAlarms()) {
                manager.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pending)
            } else {
                manager.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pending)
            }
        } catch (_: SecurityException) {
            manager.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, pending)
        }
    }

    private fun cancel(context: Context, id: String) {
        val manager = context.getSystemService(AlarmManager::class.java) ?: return
        val pending = PendingIntent.getBroadcast(
            context,
            requestCode(id),
            alarmIntent(context, id, 0L, ""),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        manager.cancel(pending)
    }

    private fun alarmIntent(context: Context, id: String, untilMicros: Long, preview: String): Intent =
        Intent(context, MoteAlarmReceiver::class.java)
            .setAction(ALARM_ACTION)
            .setData(snoozeUri(id))
            .putExtra(EXTRA_CAPTURE_ID, id)
            .putExtra(EXTRA_SNOOZE_UNTIL, untilMicros)
            .putExtra(EXTRA_SNOOZE_PREVIEW, preview)

    /**
     * Two captures must never share one PendingIntent or notification. The data
     * URI makes the Intents distinct per id, and the request code is a stable
     * 64-bit SHA-256 derivation rather than the collision-prone String.hashCode.
     */
    private fun snoozeUri(id: String): Uri = Uri.parse("mote-snooze://$id")

    private fun requestCode(id: String): Int {
        val digest = MessageDigest.getInstance("SHA-256").digest(id.toByteArray(Charsets.UTF_8))
        var hash = 0L
        for (index in 0 until 8) hash = (hash shl 8) or (digest[index].toLong() and 0xff)
        return (hash xor (hash ushr 32)).toInt()
    }

    private fun prefs(context: Context) =
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    private fun currentMicros(): Long = System.currentTimeMillis() * 1_000L
}
