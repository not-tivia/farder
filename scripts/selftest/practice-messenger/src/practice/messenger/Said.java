package practice.messenger;

import android.app.*;
import android.content.*;
import android.os.Bundle;
import android.util.Log;

/**
 * A messenger that only pretends, for phone-notes.mjs: `am broadcast -n practice.messenger/.Said --es who Ann --es text hi [--ei slot 2] [--ez quiet true]`
 * shows a notification with a Reply, like a real one's. An answer is written to the log as "to <who>: <answer>", and the notification then shows it,
 * as real ones do. `slot`: which notification; the same one for somebody else is what an answer must not fall for. `quiet`: changed without a sound.
 */
public class Said extends BroadcastReceiver {
  @Override public void onReceive(Context c, Intent i) {
    NotificationManager m = c.getSystemService(NotificationManager.class);
    m.createNotificationChannel(new NotificationChannel("chats", "Chats", NotificationManager.IMPORTANCE_HIGH));
    m.createNotificationChannel(new NotificationChannel("quiet", "Quiet", NotificationManager.IMPORTANCE_LOW));
    String who = i.getStringExtra("who"), text = i.getStringExtra("text"); int slot = i.getIntExtra("slot", 1);
    Bundle typed = RemoteInput.getResultsFromIntent(i); CharSequence answer = typed == null ? null : typed.getCharSequence("answer");
    if (answer != null) Log.i("practice", "to " + who + ": " + answer);
    if (i.getBooleanExtra("gone", false)) { m.cancel(slot); return; }
    Person me = new Person.Builder().setName("Me").build(), them = new Person.Builder().setName(who).setKey(who).build();
    Notification.MessagingStyle s = new Notification.MessagingStyle(me).addMessage(text, System.currentTimeMillis(), them);
    if (answer != null) s.addMessage(answer, System.currentTimeMillis(), (Person) null);
    // One per person, as real ones have, so an old one still goes to the one it was made for.
    Intent back = new Intent(c, Said.class).setAction("answer " + who).putExtra("who", who).putExtra("text", text).putExtra("slot", slot);
    PendingIntent p = PendingIntent.getBroadcast(c, 0, back, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_MUTABLE);
    m.notify(slot, new Notification.Builder(c, i.getBooleanExtra("quiet", false) ? "quiet" : "chats").setSmallIcon(android.R.drawable.sym_action_chat).setStyle(s)
      .addAction(new Notification.Action.Builder(null, "Reply", p).addRemoteInput(new RemoteInput.Builder("answer").setLabel("Reply").build()).build()).build());
  }
}
