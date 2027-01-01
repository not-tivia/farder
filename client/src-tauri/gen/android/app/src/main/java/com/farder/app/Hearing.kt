package com.farder.app

import android.app.Notification
import android.app.NotificationManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import org.json.JSONArray
import org.json.JSONObject

/**
 * Hears what the chosen apps tell, and hands it to the page, which passes it on to one's own computer (docs/modules/phone-notes.md).
 * The phone starts this whenever it is allowed, also without Farder being open: then nobody listens, and it forgets what it hears.
 */
class Hearing : NotificationListenerService() {
  override fun onNotificationPosted(s: StatusBarNotification) {
    try { if (s.packageName in chosen) worth(s)?.let { n -> Handler(Looper.getMainLooper()).post { MainActivity.running?.heard(n) } } } catch (_: RuntimeException) { }
  }

  /** What a person would call a new message. Null: nothing to tell. */
  private fun worth(s: StatusBarNotification): JSONObject? {
    val n = s.notification; val x = n.extras
    if (s.packageName == packageName || s.isOngoing || System.currentTimeMillis() - s.postTime > 30_000) return null
    if (n.flags and (Notification.FLAG_FOREGROUND_SERVICE or Notification.FLAG_GROUP_SUMMARY or Notification.FLAG_LOCAL_ONLY) != 0) return null
    if (n.visibility == Notification.VISIBILITY_SECRET || x.getInt(Notification.EXTRA_PROGRESS_MAX) > 0 || n.category in setOf(Notification.CATEGORY_TRANSPORT, Notification.CATEGORY_PROGRESS, Notification.CATEGORY_SERVICE)) return null
    // What the phone itself shows without a sound does not pop up on the computer either.
    val rank = Ranking()
    if (currentRanking?.getRanking(s.key, rank) == true && rank.importance < NotificationManager.IMPORTANCE_DEFAULT) return null
    val chat = NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(n); val newest = chat?.messages?.lastOrNull()
    // Without a name it is one's own, as after an answer.
    if (newest != null && newest.person == null) return null
    val group = chat?.conversationTitle?.toString().orEmpty(); val who = newest?.person?.name?.toString().orEmpty()
    val title = if (group.isNotEmpty() && who.isNotEmpty()) "$who in $group" else who.ifEmpty { x.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty() }
    val text = (newest?.text ?: x.getCharSequence(Notification.EXTRA_BIG_TEXT) ?: x.getCharSequence(Notification.EXTRA_TEXT))?.toString().orEmpty()
    if (title.isBlank() && text.isBlank()) return null
    // An app that only changes something about the same one (a clock, a tick) says nothing new.
    val said = "$title\n$text"
    if (told.put(s.key, said) == said) return null
    return JSONObject().put("app", name(this, s.packageName)).put("title", title.take(200)).put("text", text.take(2000))
  }

  override fun onNotificationRemoved(s: StatusBarNotification) { told.remove(s.key) }

  companion object {
    /** Set by the page, so empty until the PIN was right. */
    @Volatile var chosen: Set<String> = emptySet()
    private val told = object : LinkedHashMap<String, String>() { override fun removeEldestEntry(e: MutableMap.MutableEntry<String, String>?) = size > 200 }

    fun allowed(c: Context) = c.packageName in NotificationManagerCompat.getEnabledListenerPackages(c)

    /** The phone's own page for it; no app can allow this to itself. */
    fun settings(c: Context): Intent = if (Build.VERSION.SDK_INT >= 30)
      Intent(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS).putExtra(Settings.EXTRA_NOTIFICATION_LISTENER_COMPONENT_NAME, ComponentName(c, Hearing::class.java).flattenToString())
    else Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS)

    private fun name(c: Context, id: String): String =
      try { c.packageManager.run { getApplicationLabel(getApplicationInfo(id, 0)).toString() } } catch (_: Exception) { id }

    /** Every app with an icon to open it. */
    fun apps(c: Context): JSONArray = c.packageManager.queryIntentActivities(Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER), 0)
      .map { it.activityInfo.packageName }.distinct().filter { it != c.packageName }
      .fold(JSONArray()) { all, id -> all.put(JSONObject().put("id", id).put("name", name(c, id))) }
  }
}
