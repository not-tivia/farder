import test from "node:test";
import assert from "node:assert/strict";
const { pickSource, serverLanguage, words, fit } = await import(process.env.NAMES_JS);
const reader = (o = {}) => ({ target: "en", installed: ["zh", "es", "fr", "de"], chosen: null, found: null, ...o });

test("other letters decide by themselves, only with a downloaded language", () => {
  assert.equal(pickSource("\u516c\u544a", reader()), "zh");
  assert.equal(pickSource("\u516c\u544a", reader({ installed: ["es"] })), null);
  assert.equal(pickSource("\u516c\u544a", reader({ installed: ["ja"] })), "ja");
  assert.equal(pickSource("\u304a\u77e5\u3089\u305b", reader({ installed: ["zh"] })), null);
  assert.equal(pickSource("\u043d\u043e\u0432\u043e\u0441\u0442\u0438", reader({ installed: ["ru", "uk"] })), "ru");
  assert.equal(pickSource("\u043d\u043e\u0432\u0438\u043d\u0438 \u0457", reader({ installed: ["ru", "uk"] })), "uk");
  assert.equal(pickSource("\u516c\u544a", reader({ target: "zh", installed: ["en", "ja"] })), null);
});

const of = (names, topics = [], target = "en") => serverLanguage(names.split("|"), topics, target);

test("English servers are left alone", () => {
  for (const names of [
    "general|announcements|rules|welcome|off-topic|gaming|music|memes|voice lounge",
    "General|Lobby|AFK|LFG|clips|screenshots|bot-commands|suggestions|Casual hangout",
    "general|random|dev|backend|design|standup|releases",
    "info|roles|patch-notes|market|trading|guild|raids|pvp|loot-council|strategy",
    "text channels|voice channels|general", "general", "minecraft|valorant|league-of-legends|overwatch|apex",
    "taverna|die-hard|la-la-land|el-dorado|chat|arte-factory", "music-production|mixing|mastering|samples|plugins|feedback",
    "anime|manga|art|memes|selfies|food|pets|travel", "foto|video|memes|rules|news",
  ]) assert.equal(of(names, ["What to watch, and when", "Team comps, tier lists, meta talk", "Post your best clips and screenshots here"]), null, names);
});

test("a server in another language is found out from its names", () => {
  for (const [lang, names] of Object.entries({
    es: "reglas|anuncios|bienvenida|charla-general|fuera-de-tema|juegos|m\u00fasica|capturas|Sala de voz",
    pt: "geral|an\u00fancios|regras|boas-vindas|jogos|m\u00fasica|sala-de-voz|sugest\u00f5es",
    fr: "g\u00e9n\u00e9ral|annonces|r\u00e8gles|bienvenue|hors-sujet|jeux|musique|salon vocal",
    de: "allgemein|ank\u00fcndigungen|regeln|willkommen|spiele|musik|sprachkanal|memes",
    it: "generale|annunci|regole|benvenuto|giochi|musica|sala vocale",
    nl: "algemeen|aankondigingen|regels|welkom|spellen|muziek|spraakkanaal",
    pl: "og\u00f3lny|og\u0142oszenia|zasady|witamy|gry|muzyka|kana\u0142 g\u0142osowy",
  })) assert.equal(of(names), lang, names);
  assert.equal(of("general|chat|normas|noticias|eventos|torneos|ayuda|soporte|memes"), "es");
  assert.equal(of("chat|clips", ["Lee las reglas antes de escribir en el servidor.", "Noticias y novedades del servidor"]), "es");
  assert.equal(of("rules|announcements|music", [], "es"), "en");
  assert.equal(of("reglas|m\u00fasica|anuncios", [], "es"), null);
});

test("one word is not enough, and neither is a language that is not downloaded", () => {
  assert.equal(of("general|reglas|chat"), null);
  assert.equal(pickSource("regras", reader({ found: "pt" })), null);
  assert.equal(pickSource("reglas", reader({ found: "es" })), "es");
  assert.equal(pickSource("off-topic", reader({ found: "es" })), null);
  assert.equal(pickSource("rules", reader({ chosen: "es" })), null);
});

test("a long text speaks for itself", () => {
  const es = "Nos vemos todos el viernes por la noche para jugar juntos y hablar de las novedades del servidor.";
  assert.equal(pickSource(es, reader()), "es");
  assert.equal(pickSource(es, reader({ installed: ["zh"] })), null);
  assert.equal(pickSource("We meet on Friday night to play together and to talk about what is new on the server.", reader({ found: "es" })), null);
});

test("a choice for the server goes first", () => {
  assert.equal(pickSource("reglas", reader({ chosen: "es" })), "es");
  assert.equal(pickSource("\u516c\u544a", reader({ chosen: "none" })), null);
  assert.equal(pickSource("\u516c\u544a", reader({ chosen: "es" })), "zh");
  assert.equal(pickSource("rules", reader({ chosen: "zh" })), null);
  assert.equal(pickSource("reglas", reader({ chosen: "es", installed: ["zh"] })), null);
});

test("nothing to translate in signs and numbers", () => {
  for (const t of ["", "---", "123", "\ud83c\udfae"]) assert.equal(pickSource(t, reader({ chosen: "es" })), null);
});

test("emoji, dashes and small letters keep their place", () => {
  assert.deepEqual(words("\ud83d\udce2\u2502\u516c\u544a"), { before: "\ud83d\udce2\u2502", core: "\u516c\u544a", after: "", dashed: false });
  assert.equal(fit("\ud83d\udce2\u2502\u516c\u544a", "Announcement."), "\ud83d\udce2\u2502Announcement");
  assert.equal(words("sala-de-voz").core, "sala de voz");
  assert.equal(fit("sala-de-voz", "Voice room"), "voice-room");
  assert.equal(fit("Hola a todos!", "Hello everyone!"), "Hello everyone!");
});

test("a translation that says nothing new or runs away is not shown", () => {
  assert.equal(fit("general", "General"), null);
  assert.equal(fit("\u516c\u544a", ""), null);
  assert.equal(fit("\u516c\u544a", "the the ".repeat(40)), null);
});
