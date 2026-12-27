# Translated names (`client/src/lib/translation/names.ts`, `nameStore.ts`, `components/ServerText.tsx`)

**Purpose:** channel names, categories, topics and event titles and descriptions in the reader's language, by themselves,
with the languages that are downloaded already. Pointing at one shows the original. Nothing is ever downloaded for it and
nothing leaves the computer: it is the engine that translates messages.

## Which language is it?
`pickSource` answers for one text, in this order:
1. **Other letters** (Chinese, Cyrillic, Arabic, ...) say it by themselves.
2. A name of words that are usual in the reader's language, or everywhere (`off-topic`, `memes`), stays.
3. **The language chosen for the server** in Settings > Translation ("Do not translate" is one of the choices).
4. A text of 60 characters or more that is clearly one language.
5. **The language of the server** (`serverLanguage`), for names in Latin letters.

`serverLanguage` lets every name vote through a list of what channels are usually called in 14 languages, and every topic
through `franc`. It takes two votes, and more than any other language has. `franc` alone is wrong on lists of names:
it takes "general random dev backend design standup" for German. When in doubt a server is left alone, and its language can be chosen.

## Good to know
- Translations are in memory only and go with the translated messages (`clearAll`).
- `engine.ts` puts everything in one line, messages before names: the engine drops a waiting text when another comes. After
  15 seconds without work it is closed, which gives its memory (about 700 MB) back; the next text starts it again.
- Originals stay in edit dialogs, search, notifications, mentions, the buddy list and threads.
- One-word names can come out odd ("anuncios" became "ads"): there is no sentence around them to go by.

## Tests
`client/tests/names.test.mjs`; selftest scenario `names` (the real engine in the real app, with zh-en from this computer).
