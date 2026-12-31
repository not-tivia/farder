package com.farder.app

import android.app.Notification
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import androidx.core.app.NotificationChannelCompat
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.Person
import androidx.core.app.RemoteInput
import androidx.core.app.ServiceCompat
import org.json.JSONObject

/** Keeps Farder running while it is in the background, for whoever switched that on. It does nothing itself: the page stays connected. */
class Awake : Service() {
  /** Without it the processor sleeps while the phone lies there, and the server takes Farder for gone. */
  private var lock: PowerManager.WakeLock? = null

  override fun onDestroy() { lock?.release(); lock = null; super.onDestroy() }

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    Notes.channels(this)
    val n = NotificationCompat.Builder(this, Notes.QUIET).setSmallIcon(R.drawable.ic_note).setContentTitle("Farder stays connected")
      .setContentText("So messages reach you. Switch it off in Farder's settings.").setOngoing(true).setSilent(true).setContentIntent(Notes.open(this, null))
      .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE).build()
    ServiceCompat.startForeground(this, 1, n, if (Build.VERSION.SDK_INT >= 34) ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE else 0)
    if (lock == null) lock = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "farder:connected").apply { setReferenceCounted(false); acquire() }
    // Not started again by the phone: without the page, and the PIN, there would be nothing to keep.
    return START_NOT_STICKY
  }

  // Swiped away: Farder is closed then, and says nothing else.
  override fun onTaskRemoved(rootIntent: Intent?) { stopSelf() }
}

/** While a call is on: keeps the microphone and Farder awake with the screen off, and says so where everybody sees it. */
class InCall : Service() {
  private var lock: PowerManager.WakeLock? = null

  override fun onDestroy() { lock?.release(); lock = null; super.onDestroy() }

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    if (intent?.action == LEAVE) {
      // The page ends the call, and that ends this. Without a page there is no call.
      if (MainActivity.running?.hangUp() != true) stopSelf()
      return START_NOT_STICKY
    }
    Notes.channels(this)
    val leave = PendingIntent.getService(this, 0, Intent(this, InCall::class.java).setAction(LEAVE), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    val n = NotificationCompat.Builder(this, Notes.CALL).setSmallIcon(R.drawable.ic_note).setContentText("You are in a call. Farder uses the microphone.")
      // The phone's own look for a call: its button is there without unfolding anything.
      .setStyle(NotificationCompat.CallStyle.forOngoingCall(Person.Builder().setName("Farder").setImportant(true).build(), leave))
      .setOngoing(true).setSilent(true).setCategory(NotificationCompat.CATEGORY_CALL).setContentIntent(Notes.open(this, null))
      .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE).build()
    try { ServiceCompat.startForeground(this, 3, n, if (Build.VERSION.SDK_INT >= 30) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else 0) }
    catch (_: Exception) { stopSelf(); return START_NOT_STICKY } // the phone changed its mind: the call goes on as long as Farder is in front
    if (lock == null) lock = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "farder:call").apply { setReferenceCounted(false); acquire() }
    return START_NOT_STICKY
  }

  // Swiped away: the call ends with Farder. All of it, so that no microphone goes on without a window.
  override fun onTaskRemoved(rootIntent: Intent?) { stopSelf(); android.os.Process.killProcess(android.os.Process.myPid()) }

  companion object { const val LEAVE = "com.farder.app.LEAVE" }
}

/** The notifications about messages: one for each chat, the newest. The page decides what they say. */
object Notes {
  const val QUIET = "awake"
  const val CALL = "call"
  private const val LOUD = "messages"
  private const val WORDS = "words"

  /** How often each chat has shown something, so that only what is still the newest is taken away again. */
  private val turns = HashMap<String, Int>()

  fun channels(c: Context) = NotificationManagerCompat.from(c).createNotificationChannelsCompat(listOf(
    NotificationChannelCompat.Builder(LOUD, NotificationManagerCompat.IMPORTANCE_HIGH).setName("Messages").build(),
    NotificationChannelCompat.Builder(CALL, NotificationManagerCompat.IMPORTANCE_LOW).setName("A call that is on").setShowBadge(false).build(),
    NotificationChannelCompat.Builder(QUIET, NotificationManagerCompat.IMPORTANCE_MIN).setName("Staying connected").setShowBadge(false).build()))

  /** `chat`: "server|channel", or null for Farder itself. */
  fun open(c: Context, chat: String?): PendingIntent = PendingIntent.getActivity(c, chat.hashCode(),
    Intent(c, MainActivity::class.java).setAction(if (chat == null) Intent.ACTION_MAIN else CHAT).putExtra(CHAT, chat).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)

  fun show(c: Context, n: JSONObject) {
    channels(c)
    val chat = n.optString("chat").ifEmpty { null }; val title = n.optString("title"); val text = n.optString("text")
    val b = NotificationCompat.Builder(c, LOUD).setSmallIcon(R.drawable.ic_note).setContentTitle(title).setContentText(text).setStyle(NotificationCompat.BigTextStyle().bigText(text))
      .setCategory(NotificationCompat.CATEGORY_MESSAGE).setVisibility(NotificationCompat.VISIBILITY_PRIVATE).setPriority(NotificationCompat.PRIORITY_HIGH).setAutoCancel(true)
      .setContentIntent(open(c, chat)).setSilent(n.optBoolean("quiet"))
    if (chat != null && n.optBoolean("reply")) {
      // It has to be changeable: that is how the phone puts the words in. It goes to a part of Farder that no other app can reach.
      val to = PendingIntent.getBroadcast(c, chat.hashCode(), Intent(c, Reply::class.java).putExtra(CHAT, chat), PendingIntent.FLAG_UPDATE_CURRENT or (if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0))
      b.addAction(NotificationCompat.Action.Builder(0, "Reply", to).addRemoteInput(RemoteInput.Builder(WORDS).setLabel("Reply").build())
        .setSemanticAction(NotificationCompat.Action.SEMANTIC_ACTION_REPLY).setShowsUserInterface(false).setAuthenticationRequired(true).build())
    }
    val key = chat ?: "farder"; val turn = synchronized(turns) { ((turns[key] ?: 0) + 1).also { turns[key] = it } }
    // One that was answered is kept by the phone, whatever is taken away right then: so it says "Sent", and goes a moment later.
    if (n.has("ms")) Handler(Looper.getMainLooper()).postDelayed({ if (synchronized(turns) { turns[key] } == turn) NotificationManagerCompat.from(c).cancel(key, 2) }, n.optLong("ms"))
    try { NotificationManagerCompat.from(c).notify(key, 2, b.build()) } catch (_: SecurityException) { } // not allowed any more: then none
  }

  /** All about messages; the one that says Farder stays connected cannot be taken away like that. */
  fun allGone(c: Context) = NotificationManagerCompat.from(c).cancelAll()

  fun words(i: Intent): String? = RemoteInput.getResultsFromIntent(i)?.getCharSequence(WORDS)?.toString()
  const val CHAT = "com.farder.app.CHAT"
}

/** Words written in a notification. The page sends them, the way it sends everything, and says what became of it. */
class Reply : BroadcastReceiver() {
  override fun onReceive(c: Context, i: Intent) {
    val chat = i.getStringExtra(Notes.CHAT) ?: return; val words = Notes.words(i) ?: return
    if (MainActivity.running?.reply(chat, words) == true) Notes.show(c, JSONObject().put("chat", chat).put("title", "Sending...").put("text", words).put("quiet", true))
    else Notes.show(c, JSONObject().put("chat", chat).put("title", "Not sent: Farder was closed").put("text", words).put("quiet", true))
  }
}
