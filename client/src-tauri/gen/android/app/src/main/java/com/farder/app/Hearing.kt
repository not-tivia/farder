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
    // As some apps write one's own.
    if (newest != null && newest.person?.name == chat?.user?.name && newest.person?.key == chat?.user?.key) return null
    val title = if (group.isNotEmpty() && who.isNotEmpty()) "$who in $group" else who.ifEmpty { x.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty() }
    val text = (newest?.text ?: x.getCharSequence(Notification.EXTRA_BIG_TEXT) ?: x.getCharSequence(Notification.EXTRA_TEXT))?.toString().orEmpty()
    if (title.isBlank() && text.isBlank()) return null
    // An app that only changes something about the same one (a clock, a tick) says nothing new.
    val said = "$title\n$text"
    if (told.put(s.key, said) == said) return null
    val note = JSONObject().put("app", name(this, s.packageName)).put("title", title.take(200)).put("text", text.take(2000))
    if (answers && replyOf(n) != null) synchronized(open) {
      // The same conversation keeps its name; one that the app now uses for somebody else gets a new one.
      val place = placeOf(n); val before = open[s.key]
      open[s.key] = (if (before?.place == place) before else Open(mine + java.util.UUID.randomUUID().toString().take(13), place)).also { note.put("answer", it.name) }
    }
    return note
  }

  override fun onNotificationRemoved(s: StatusBarNotification) { told.remove(s.key); synchronized(open) { open.remove(s.key) } }

  override fun onListenerConnected() { here = this }
  override fun onListenerDisconnected() { if (here === this) here = null }
  override fun onDestroy() { if (here === this) here = null; super.onDestroy() }

  /** One that can be answered. `name`: how the computer calls it. `place`: whom it was about then. */
  private class Open(val name: String, val place: String)

  companion object {
    /** Set by the page, so empty until the PIN was right. */
    @Volatile var chosen: Set<String> = emptySet()
    /** Answers from the computer are allowed. Set by the page. */
    @Volatile var answers = false
    /** In front of every name given out since Farder started: how an answer meant for another phone is told apart. */
    private val mine = java.util.UUID.randomUUID().toString().take(8) + "-"
    private val open = HashMap<String, Open>()
    @Volatile private var here: Hearing? = null

    private fun replyOf(n: Notification) = n.actions?.firstOrNull { a -> a.actionIntent != null && a.remoteInputs?.any { it.allowFreeFormInput } == true }

    /** Whom it is about, whoever wrote last. */
    private fun placeOf(n: Notification): String {
      val chat = NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(n); val group = chat?.conversationTitle?.toString().orEmpty()
      val who = chat?.messages?.lastOrNull { it.person != null && !(it.person?.name == chat.user.name && it.person?.key == chat.user.key) }?.person
      return JSONArray().put(n.shortcutId ?: "").put(group.ifEmpty { who?.let { "${it.key} ${it.name}" } ?: n.extras.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty() }).toString()
    }

    /** Writes an answer the way the phone does when one types it into the notification. Null: that one is another phone's. */
    fun answer(c: Context, to: String, words: String): JSONObject? {
      if (!to.startsWith(mine)) return null
      if (!answers) return JSONObject().put("error", "Answers are switched off on your phone.")
      val gone = JSONObject().put("error", "That notification is gone from your phone.")
      val (key, o) = synchronized(open) { open.entries.firstOrNull { it.value.name == to }?.toPair() } ?: return gone
      // As it is NOW: the app may have changed it since, without a word worth telling. An answer must never reach somebody else.
      val n = try { here?.getActiveNotifications(arrayOf(key))?.firstOrNull() } catch (_: RuntimeException) { null }?.also { if (it.packageName !in chosen) return JSONObject().put("error", "That app is switched off on your phone.") }?.notification ?: return gone
      if (placeOf(n) != o.place) return JSONObject().put("error", "That notification is about somebody else by now.")
      val reply = replyOf(n) ?: return JSONObject().put("error", "That one takes no answers any more.")
      if (Build.VERSION.SDK_INT >= 31 && reply.isAuthenticationRequired && c.getSystemService(android.app.KeyguardManager::class.java).isDeviceLocked) return JSONObject().put("error", "Your phone has to be unlocked for that.")
      return try {
        val all = reply.remoteInputs; val with = Intent(); val said = android.os.Bundle()
        for (r in all) if (r.allowFreeFormInput) said.putCharSequence(r.resultKey, words)
        android.app.RemoteInput.addResultsToIntent(all, with, said)
        reply.actionIntent.send(c, 0, with)
        JSONObject().put("where", "sent")
      } catch (_: android.app.PendingIntent.CanceledException) { JSONObject().put("error", "The app on your phone did not take it.") }
    }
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
