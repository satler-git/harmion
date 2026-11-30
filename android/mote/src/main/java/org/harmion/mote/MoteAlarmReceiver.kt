package org.harmion.mote

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** Delivers a snooze reminder even when the app process is not running. */
class MoteAlarmReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val id = intent.getStringExtra(EXTRA_CAPTURE_ID) ?: return
        val until = intent.getLongExtra(EXTRA_SNOOZE_UNTIL, 0L).takeIf { it > 0L } ?: return
        val preview = intent.getStringExtra(EXTRA_SNOOZE_PREVIEW).orEmpty()
        MoteSnoozes.announce(context, id, until, preview)
    }
}
