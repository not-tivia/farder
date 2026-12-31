package com.farder.app

import android.content.ContentValues
import android.content.Intent
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.MediaStore
import android.system.Os
import android.view.View
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import java.io.File
import org.json.JSONObject
import android.Manifest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.app.NotificationManagerCompat

/** Only what a page cannot do itself (client/src/lib/phone.ts has the other half). */
class MainActivity : TauriActivity() {
  // Ours, in onWebViewCreate.
  override val handleBackNavigation = false
  private var page: WebView? = null
  private var ready = false
  private var link: String? = null
  private var chat: String? = null
  private var looking = false
  /** "Stay connected" is on. */
  private var staying = false
  /** What waits for the phone's own question whether Farder may show notifications. */
  private var asked: (() -> Unit)? = null
  private val mayI = registerForActivityResult(ActivityResultContracts.RequestPermission()) { asked?.invoke(); asked = null }

  companion object { /** The one Farder that runs, for words written in a notification. */ var running: MainActivity? = null }

  override fun onCreate(savedInstanceState: Bundle?) {
    // Before the Rust side starts: a phone has no home folder. This one belongs to Farder alone; other apps cannot read it.
    Os.setenv("FARDER_DATA", filesDir.path + "/farder", true)
    Os.setenv("HOME", filesDir.path, true)
    Os.setenv("TMPDIR", cacheDir.path, true)
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    running = this
    // The page stays clear of the clock, the camera's hole, the bar at the bottom and the keyboard.
    ViewCompat.setOnApplyWindowInsetsListener(findViewById<View>(android.R.id.content)) { v, all ->
      val i = all.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime())
      v.setPadding(i.left, i.top, i.right, i.bottom)
      WindowInsetsCompat.CONSUMED
    }
    tapped(intent)
  }

  override fun onDestroy() {
    if (running === this) { running = null; stopService(Intent(this, Awake::class.java)); Notes.allGone(this) }
    super.onDestroy()
  }

  // Whoever looks at Farder needs no notifications about it.
  override fun onStart() { super.onStart(); looking = true; Notes.allGone(this); away(false) }
  override fun onStop() {
    looking = false; away(true); super.onStop()
    // Android stops the clocks of a page nobody sees, and with them the way back after a lost connection. Told that it is seen, it goes on;
    // twice, because the window says it is gone a moment after this.
    if (staying) for (ms in longArrayOf(300, 2000)) page?.postDelayed({ if (!looking && staying) page?.let { it.onResume(); it.dispatchWindowVisibilityChanged(View.VISIBLE) } }, ms)
  }
  private fun away(yes: Boolean) { if (ready) page?.evaluateJavascript("window.__farderAway($yes)", null) }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    tapped(intent)
  }

  override fun onWebViewCreate(webView: WebView) {
    page = webView
    // The page knows what lies on top. With nothing left to close Farder goes to the background and stays connected as long as the phone allows.
    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        webView.evaluateJavascript("window.__farderBack ? window.__farderBack() : false") { if (it != "true") moveTaskToBack(true) }
      }
    })
    // Farder's own page only: no other address, and no page inside it.
    if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
      WebViewCompat.addWebMessageListener(webView, "farderPhone", setOf("http://tauri.localhost")) { _, message, _, isMainFrame, reply ->
        if (isMainFrame) try {
          val m = JSONObject(message.data ?: "{}"); told(m)
          // Away from the thread that draws: a big file takes a while.
          m.optJSONObject("open")?.let { o -> reply.postMessage(browse(o.optString("url")).put("id", o.optInt("id")).toString()) }
          m.optJSONObject("stay")?.let { s -> stay(s.optBoolean("on")) { reply.postMessage(it.put("id", s.optInt("id")).toString()) } }
          m.optJSONObject("note")?.let { n -> if (!looking) Notes.show(this, n) }
          m.optJSONObject("save")?.let { s -> Thread { val said = save(s).put("id", s.optInt("id")).toString(); runOnUiThread { reply.postMessage(said) } }.start() }
        } catch (_: Exception) { }
      }
    }
  }

  private fun told(m: JSONObject) {
    if (m.optBoolean("ready")) { ready = true; handOver() }
    val c = m.optJSONArray("bars") ?: return
    findViewById<View>(android.R.id.content).setBackgroundColor(Color.rgb(c.getInt(0), c.getInt(1), c.getInt(2)))
    val light = 0.299 * c.getInt(0) + 0.587 * c.getInt(1) + 0.114 * c.getInt(2) > 150
    WindowCompat.getInsetsController(window, window.decorView).run { isAppearanceLightStatusBars = light; isAppearanceLightNavigationBars = light }
  }

  /** A web address goes to the phone's browser, and nothing but a web address: other kinds could start other apps. */
  private fun browse(url: String): JSONObject {
    val u = Uri.parse(url)
    if (u.scheme?.lowercase() !in setOf("http", "https") || u.host.isNullOrEmpty()) return JSONObject().put("error", "not a web address")
    return try { startActivity(Intent(Intent.ACTION_VIEW, u).addCategory(Intent.CATEGORY_BROWSABLE)); JSONObject().put("where", "browser") }
    catch (e: Exception) { JSONObject().put("error", "nothing on this phone opens web addresses") }
  }

  /** Moves a download into the phone's downloads folder. Only what Farder itself put down for that, and nothing else of its files. */
  private fun save(s: JSONObject): JSONObject {
    try {
      val f = File(s.getString("path")).canonicalFile
      if (f.parentFile != File(cacheDir, "saved").canonicalFile) return JSONObject().put("error", "not a download")
      if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return JSONObject().put("error", "saving files needs Android 10 or newer")
      val about = ContentValues().apply {
        put(MediaStore.Downloads.DISPLAY_NAME, f.name); put(MediaStore.Downloads.MIME_TYPE, s.optString("type").ifEmpty { "application/octet-stream" })
        put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS); put(MediaStore.Downloads.IS_PENDING, 1)
      }
      val at = contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, about) ?: return JSONObject().put("error", "the phone did not take the file")
      try {
        contentResolver.openOutputStream(at)!!.use { out -> f.inputStream().use { it.copyTo(out) } }
        contentResolver.update(at, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
      } catch (e: Exception) { contentResolver.delete(at, null, null); throw e }
      val name = contentResolver.query(at, arrayOf(MediaStore.Downloads.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null } ?: f.name
      f.delete()
      return JSONObject().put("where", "Downloads/$name")
    } catch (e: Exception) { return JSONObject().put("error", "the file could not be saved") }
  }

  /** Stay connected in the background, or not. The phone asks whether notifications are fine; without them there would be no point. */
  private fun stay(on: Boolean, say: (JSONObject) -> Unit) {
    val service = Intent(this, Awake::class.java)
    staying = false
    if (!on) { stopService(service); return say(JSONObject().put("where", "off")) }
    val go = {
      say(if (!NotificationManagerCompat.from(this).areNotificationsEnabled()) JSONObject().put("error", "this phone does not let Farder show notifications: allow them in the phone's settings first")
      else try { ContextCompat.startForegroundService(this, service); staying = true; JSONObject().put("where", "on") } catch (e: Exception) { JSONObject().put("error", "the phone did not allow it") })
    }
    if (Build.VERSION.SDK_INT >= 33 && !NotificationManagerCompat.from(this).areNotificationsEnabled()) { asked = go; mayI.launch(Manifest.permission.POST_NOTIFICATIONS) } else go()
  }

  /** Words written in a notification go to the page, which sends them. False: it is not there. */
  fun reply(chat: String, words: String): Boolean {
    val p = page?.takeIf { ready } ?: return false
    p.evaluateJavascript("window.__farderReply(" + JSONObject.quote(chat) + "," + JSONObject.quote(words) + ")", null)
    return true
  }

  /** A farder:// link that was tapped somewhere. The page asks before it joins anything. */
  private fun tapped(intent: Intent?) {
    if (intent?.action == Notes.CHAT) { chat = intent.getStringExtra(Notes.CHAT); return handOver() }
    val u = intent?.data?.toString() ?: return
    if (intent.action == Intent.ACTION_VIEW && u.startsWith("farder://")) { link = u; handOver() }
  }

  private fun handOver() {
    if (!ready) return
    chat?.let { chat = null; page?.evaluateJavascript("window.__farderChat(" + JSONObject.quote(it) + ")", null) }
    val u = link ?: return
    link = null
    page?.evaluateJavascript("window.__farderLink(" + JSONObject.quote(u) + ")", null)
  }
}
