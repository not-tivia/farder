# Keyboard and screen readers

> **File(s):** `client/src/lib/pressable.ts`, `client/src/hooks/useEscape.ts`, `client/src/lib/aloud.ts`

A row or a menu item that is not a `<button>` gets one of these, or only a mouse can use it:

- `{...pressable}` on rows (servers, channels, people, choices in dialogs): reached with Tab, used with Enter or Space, announced as something to
  press. After a click with the mouse the keys do nothing to it (Space may be the key to talk). A key inside a button or box of the row does nothing to the row. The click comes from the place of the row, for cards that open there.
- `{...menuItem}` on items of a `.context-menu` (which gets `role="menu"`): Up, Down, Home, End, Enter. A menu opened with the keyboard
  (the menu key or Shift+F10 on a focused row) takes the focus and gives it back; with a mouse the focus stays where it is. Every menu closes
  with Escape (`useEscape(open, close)`).

Which row has the focus shows in every skin (`:focus-visible` in `finish.css`). A button with only an icon needs `title` or `aria-label`, a field
without a `<label>` around it needs `aria-label`.

The messages of a conversation are one stop for Tab (`{...messageList}` on the element around them): Up and Down go from message to message,
Home and End to the first and last one shown, and Enter, the menu key or Shift+F10 opens the menu of that message. After a click with the mouse the keys scroll, as before.

`NewMessagesAloud` is an invisible list that a screen reader reads out: what others write in the conversation on screen, with their name, spoilers left out.
Not what was there when it was opened, and more than three at once are only counted. A deleted message goes from it too. `LinesAloud` is the same for a small chat window.

Channels and categories are put in another order with Move Up and Move Down in their menu.

**Not there yet:** nobody has tried it with a real screen reader.
