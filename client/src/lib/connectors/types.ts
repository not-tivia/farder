// The one shape every outside chat service is turned into (see docs/modules/connectors.md).
// A connector keeps its own copy of its chats and tells the app when it changes;
// nothing here touches the DOM, Tauri or the Farder server.

export interface ExternalMessage {
  /** Increases within one chat. */
  id: number;
  author: string;
  mine: boolean;
  /** Unix seconds. */
  time: number;
  text: string;
}

export interface ExternalChat {
  /** The service's own id for the conversation. */
  id: string;
  title: string;
  messages: ExternalMessage[];
  /** Unix seconds of the last thing written, if known before any message is here. */
  last?: number;
  /** Up to which message it was read, if the connector keeps that itself. */
  read?: number;
  /** Nothing new and not among the newest: only the buddy list's search shows it. */
  quiet?: boolean;
}

export interface Connector {
  /** Short, stable, lower-case: "test", "telegram". */
  id: string;
  /** Shown next to each of its chats. */
  name: string;
  chats(): ExternalChat[];
  /** Rejects if the message did not go out. */
  send(chatId: string, text: string): Promise<void>;
  /** This chat is on screen up to this message. */
  markRead?(chatId: string, messageId: number): void;
  /** Start receiving; `onChange` is called whenever `chats()` would differ. Returns the stop function. */
  start(onChange: () => void): () => void;
}
