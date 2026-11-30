package org.harmion.mote

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** Re-arms snooze reminders after a reboot; AlarmManager loses them at boot. */
class MoteBootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == Intent.ACTION_BOOT_COMPLETED) MoteSnoozes.restore(context)
    }
}
