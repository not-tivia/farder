// Which language a short text of a server (a channel name, a topic, an event) is in, and how to put its translation back
// into the same shape. No imports of the app here: tested by client/tests/names.test.mjs. See docs/modules/translation-names.md.

import { francAll } from "franc-min";
import { iso3to1 } from "./lang";

/** Languages by the letters they use, the likeliest first. Everything else is Latin letters. */
const SCRIPTS: [RegExp, string[]][] = [
  [/[\u3040-\u30ff]/, ["ja"]],
  [/[\uac00-\ud7af\u1100-\u11ff]/, ["ko"]],
  [/\p{Script=Han}/u, ["zh", "ja"]],
  [/[\u0456\u0457\u0454\u0491]/i, ["uk"]],
  [/\p{Script=Cyrillic}/u, ["ru", "uk"]],
  [/[\u067e\u0686\u06af\u06cc]/, ["fa"]],
  [/\p{Script=Arabic}/u, ["ar", "fa"]],
  [/\p{Script=Greek}/u, ["el"]],
  [/\p{Script=Hebrew}/u, ["he"]],
  [/\p{Script=Thai}/u, ["th"]],
  [/\p{Script=Devanagari}/u, ["hi"]],
  [/\p{Script=Bengali}/u, ["bn"]],
];

/** The languages whose letters these are, or null for Latin letters (or no letters). */
function byLetters(text: string): string[] | null {
  return SCRIPTS.find(([re]) => re.test(text))?.[1] ?? null;
}

const isLatin = (lang: string) => !SCRIPTS.some(([, langs]) => langs.includes(lang));

/**
 * What channels are usually called. Statistics about letters (franc) are for sentences: on a list of names they take
 * "general random dev backend design" for German. Words used in several languages (chat, bot, clips, memes) are in none.
 */
const USUAL: Record<string, string> = {
  en: "announcements rules welcome introductions news events help support questions feedback suggestions random music games movies pictures photos art food pets jokes lounge room channels voice off-topic off topic trading looking for group updates links resources the and of your our",
  es: "anuncios reglas normas bienvenida bienvenidos bienvenido presentaciones noticias novedades eventos ayuda soporte preguntas dudas sugerencias charla juegos música musica películas peliculas fotos arte comida mascotas chistes sala voz tema temas comercio buscar grupo capturas comandos enlaces recursos fuera del los las",
  pt: "anúncios anuncios avisos regras boas-vindas boas vindas apresentações novidades notícias eventos ajuda suporte perguntas dúvidas sugestões conversa jogos música filmes fotos arte comida piadas sala voz assunto geral procurando grupo capturas comandos dos das bate-papo",
  fr: "annonces règles règlement reglement bienvenue présentations presentations actualités nouvelles événements aide entraide questions suggestions discussion discussions générale général jeux musique films images photos nourriture animaux blagues salon salons vocal vocaux hors-sujet hors sujet recherche groupe captures commandes liens ressources les des",
  de: "ankündigungen regeln willkommen vorstellung vorstellungen neuigkeiten veranstaltungen hilfe unterstützung fragen vorschläge plauderecke allgemein allgemeines spiele musik filme bilder fotos kunst essen haustiere witze sprachkanal sprachkanäle raum handel gruppensuche befehle links und der die",
  it: "annunci regole benvenuto benvenuti presentazioni novità notizie eventi aiuto supporto domande suggerimenti chiacchiere generale giochi musica film foto arte cibo animali barzellette sala stanza vocale scambi cerca gruppo comandi risorse fuori tema dei delle",
  nl: "aankondigingen mededelingen regels welkom voorstellen nieuws evenementen hulp vragen suggesties algemeen spellen spelletjes muziek films foto's kunst eten huisdieren grappen kletsen spraakkanaal kamer handel groep zoeken opdrachten het van een",
  pl: "ogłoszenia zasady regulamin witamy powitania aktualności wydarzenia pomoc pytania sugestie propozycje ogólny ogólne rozmowy gry muzyka filmy zdjęcia sztuka jedzenie zwierzęta żarty głosowy pokój handel szukam grupy komendy",
  sv: "meddelanden regler välkommen nyheter evenemang hjälp frågor förslag allmänt spel musik filmer bilder mat husdjur skämt röstkanal rum och",
  tr: "duyurular kurallar hoşgeldiniz haberler etkinlikler yardım sorular öneriler genel sohbet oyunlar oyun müzik filmler resimler yemek ses odası odası",
  id: "pengumuman peraturan aturan selamat datang berita acara bantuan pertanyaan saran umum obrolan permainan musik film gambar makanan suara ruang",
  cs: "oznámení pravidla vítejte novinky události pomoc otázky návrhy obecné hry hudba filmy obrázky jídlo hlasový místnost",
  ro: "anunțuri reguli bun venit noutăți evenimente ajutor întrebări sugestii jocuri muzică filme poze mâncare voce cameră",
  hu: "közlemények bejelentések szabályok üdvözlet hírek események segítség kérdések javaslatok általános játékok zene filmek képek étel hang szoba",
};
const usual = new Map(Object.entries(USUAL).map(([l, w]) => [l, new Set(w.split(" "))]));
const NOWHERE = new Set("general chat bot bots clips memes meme spam nsfw staff admin mod gaming server info lfg afk dev vip".split(" "));

const wordsOf = (name: string) => name.toLowerCase().split(/[^\p{L}\p{N}']+/u).filter((w) => /\p{L}/u.test(w));

/** Nothing here needs a translation: every word is usual in the reader's language or everywhere, like "off-topic". */
export const plain = (name: string, target: string) => wordsOf(name).every((w) => NOWHERE.has(w) || !!usual.get(target)?.has(w));

/** The language of a sentence in Latin letters when it is clear: the reader's own, or one the reader's fits badly. */
function ofSentence(text: string, target: string): string | null {
  if (text.trim().length < 25) return null;
  const all = francAll(text).map(([l, score]) => [iso3to1(l), score] as const);
  const best = all[0]?.[0];
  if (!best || !isLatin(best)) return null;
  // English topics of a few words score down to 0.65 for English, Spanish ones mostly under 0.6.
  return best !== target && (all.find(([l]) => l === target)?.[1] ?? 0) > 0.62 ? null : best;
}

/**
 * The language of a server whose names are in Latin letters, from its names and topics, or null when that is not clear.
 * Each votes for the languages it can be. It takes two votes, more than any other language has, the reader's own included:
 * leaving names alone is a small mistake, "translating" names that were fine is a big one.
 */
export function serverLanguage(names: string[], topics: string[], target: string): string | null {
  const votes = new Map<string, number>();
  const vote = (l: string) => votes.set(l, (votes.get(l) ?? 0) + 1);
  for (const n of names) {
    const w = wordsOf(n);
    for (const [l, known] of usual) if (w.some((x) => known.has(x))) vote(l);
  }
  for (const t of topics) { const l = ofSentence(t, target); if (l) vote(l); }
  const [first, second] = [...votes].sort((a, b) => b[1] - a[1]);
  return first && first[0] !== target && first[1] >= 2 && first[1] > (second?.[1] ?? 0) ? first[0] : null;
}

export interface Reader {
  /** What the reader reads. */
  target: string;
  /** Languages with a downloaded translation into that. */
  installed: string[];
  /** The language chosen for this server, "none" to leave it alone, or null to find out. */
  chosen: string | null;
  /** What `serverLanguage` found. */
  found: string | null;
}

/** The language to translate `text` from, or null to leave it as it is. Never one that is not downloaded. */
export function pickSource(text: string, r: Reader): string | null {
  if (r.chosen === "none" || !/\p{L}/u.test(text)) return null;
  const letters = byLetters(text);
  if (letters) {
    if (letters.includes(r.target)) return null;
    if (r.chosen && letters.includes(r.chosen) && r.installed.includes(r.chosen)) return r.chosen;
    return letters.find((l) => r.installed.includes(l)) ?? null;
  }
  if (plain(text, r.target)) return null;
  const own = ofSentence(text, r.target);
  if (own === r.target) return null;
  // Something long, like the description of an event, speaks for itself.
  const src = r.chosen ?? (text.length >= 60 ? own : null) ?? r.found;
  return src && src !== r.target && isLatin(src) && r.installed.includes(src) ? src : null;
}

/** The words of a name, without the emoji and signs around them (the engine makes nonsense of those). */
export function words(name: string): { before: string; core: string; after: string; dashed: boolean } {
  const [, before, core, after] = /^([^\p{L}\p{N}]*)(.*?)([^\p{L}\p{N}]*)$/su.exec(name)!;
  const dashed = !/\s/.test(core) && /[-_]/.test(core);
  return { before, core: dashed ? core.replace(/[-_]+/g, " ") : core, after, dashed };
}

/** The translation in the shape of the original, or null when it says nothing new or makes no sense. */
export function fit(name: string, translated: string): string | null {
  const w = words(name);
  // The signs at the end stand in `after`; the engine likes to add its own.
  let t = translated.trim().replace(/[.!?\u3002\uff01\uff1f]+$/, "");
  // On a word or two the engine sometimes repeats itself without end.
  if (!t || t.length > 40 + w.core.length * 6) return null;
  if (t.toLowerCase() === w.core.toLowerCase()) return null;
  if (byLetters(w.core) === null && w.core === w.core.toLowerCase()) t = t.toLowerCase();
  if (w.dashed) t = t.replace(/\s+/g, "-");
  const signs: Record<string, string> = { "\u3002": ".", "\uff01": "!", "\uff1f": "?" };
  return w.before + t + w.after.replace(/[\u3002\uff01\uff1f]/g, (c) => signs[c]);
}
