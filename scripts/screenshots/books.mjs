// The demo library of the README screenshots: public-domain works only (authors dead for more than 70 years).
// Covers: public-domain artwork (art.mjs) with own typography (covers.mjs) – no modern cover art.
// motif: crime, gothic, sea, west, space, fairy, deco, frame, mountain, city, rose, letter

/** Search words for a public-domain picture on Wikimedia Commons (art.mjs). */
const ART = {
 "Eine Studie in Scharlachrot": "Beeton's Christmas Annual 1887 A Study in Scarlet",
 "Das Zeichen der Vier": "Sidney Paget Speckled Band",
 "Der Hund der Baskervilles": "Sidney Paget Hound of the Baskervilles hound",
 "Das Tal der Furcht": "Sidney Paget Sherlock Holmes Strand Magazine",
 "Winnetou I": "Sascha Schneider Winnetou I",
 "Winnetou II": "Sascha Schneider Winnetou II",
 "Winnetou III": "Sascha Schneider Winnetou III",
 "Reise um die Erde in 80 Tagen": "Around the World in Eighty Days Neuville Benett elephant",
 "20.000 Meilen unter dem Meer": "20000 Leagues Under the Sea Neuville",
 "Reise zum Mittelpunkt der Erde": "Journey to the Center of the Earth Riou",
 "Dracula": "Dracula 1901 Constable cover",
 "Frankenstein": "Frankenstein 1831 frontispiece Holst",
 "Die Verwandlung": "Photochrom Prague Old Town",
 "Der Process": "Lesser Ury Berlin street night",
 "Effi Briest": "Krøyer Summer Evening on Skagen Beach",
 "Faust": "Delacroix Faust Mephistopheles lithograph",
 "Die Leiden des jungen Werther": "Caspar David Friedrich moonrise sea",
 "Die Räuber": "Carl Blechen gorge",
 "Der Schimmelreiter": "Aivazovsky storm sea night",
 "Der Sandmann": "Fuseli The Nightmare 1781",
 "Kinder- und Hausmärchen": "Otto Ubbelohde Grimm Rotkäppchen",
 "Die schönsten Märchen": "Vilhelm Pedersen Andersen",
 "Die Schatzinsel": "N. C. Wyeth Treasure Island",
 "Dr. Jekyll und Mr. Hyde": "Grimshaw London night",
 "Die Zeitmaschine": "Robida Le Vingtième Siècle",
 "Der Krieg der Welten": "Alvim Corrêa War of the Worlds",
 "Stolz und Vorurteil": "Hugh Thomson Pride and Prejudice",
 "Emma": "C. E. Brock Emma Austen",
 "Jane Eyre": "Jane Eyre Edmund Garrett",
 "Eine Weihnachtsgeschichte": "John Leech Christmas Carol Fezziwig",
 "Oliver Twist": "George Cruikshank Oliver Twist",
 "Anna Karenina": "Kramskoi Portrait of an Unknown Woman 1883",
 "Schuld und Sühne": "Photochrom Saint Petersburg",
 "Alice im Wunderland": "Tenniel Mad Tea Party coloured",
 "Pinocchio": "Carlo Chiostri Pinocchio",
 "Heidi": "Ferdinand Hodler Eiger Mönch Jungfrau",
 "Buddenbrooks": "Photochrom Lübeck",
 "Der Zauberberg": "Kirchner Davos winter",
 "Moby Dick": "Garneray whale fishery",
 "Die Abenteuer des Tom Sawyer": "True Williams Tom Sawyer",
 "Der Untergang des Hauses Usher": "Harry Clarke Usher 1919 Tales of Mystery",
 "Nils Holgersson": "Bruno Liljefors wild geese"
};

export const BOOKS = [
  ["Arthur Conan Doyle", "Eine Studie in Scharlachrot", "Sherlock Holmes", "1", "crime", 0, "Krimi"],
  ["Arthur Conan Doyle", "Das Zeichen der Vier", "Sherlock Holmes", "2", "crime", 1, "Krimi"],
  ["Arthur Conan Doyle", "Der Hund der Baskervilles", "Sherlock Holmes", "3", "gothic", 2, "Krimi"],
  ["Arthur Conan Doyle", "Das Tal der Furcht", "Sherlock Holmes", "4", "crime", 3, "Krimi"],
  ["Karl May", "Winnetou I", "Winnetou", "1", "west", 4, "Abenteuer"],
  ["Karl May", "Winnetou II", "Winnetou", "2", "west", 5, "Abenteuer"],
  ["Karl May", "Winnetou III", "Winnetou", "3", "west", 6, "Abenteuer"],
  ["Jules Verne", "Reise um die Erde in 80 Tagen", null, null, "deco", 7, "Abenteuer"],
  ["Jules Verne", "20.000 Meilen unter dem Meer", null, null, "sea", 8, "Science-Fiction"],
  ["Jules Verne", "Reise zum Mittelpunkt der Erde", null, null, "mountain", 9, "Science-Fiction"],
  ["Bram Stoker", "Dracula", null, null, "gothic", 1, "Klassiker"],
  ["Mary Shelley", "Frankenstein", null, null, "gothic", 3, "Klassiker"],
  ["Franz Kafka", "Die Verwandlung", null, null, "letter", 6, "Klassiker"],
  ["Franz Kafka", "Der Process", null, null, "city", 9, "Klassiker"],
  ["Theodor Fontane", "Effi Briest", null, null, "rose", 4, "Klassiker"],
  ["Johann Wolfgang von Goethe", "Faust", null, null, "frame", 1, "Klassiker"],
  ["Johann Wolfgang von Goethe", "Die Leiden des jungen Werther", null, null, "rose", 2, "Klassiker"],
  ["Friedrich Schiller", "Die Räuber", null, null, "letter", 3, "Klassiker"],
  ["Theodor Storm", "Der Schimmelreiter", null, null, "sea", 5, "Klassiker"],
  ["E. T. A. Hoffmann", "Der Sandmann", null, null, "gothic", 7, "Klassiker"],
  ["Brüder Grimm", "Kinder- und Hausmärchen", null, null, "fairy", 0, "Kinder"],
  ["Hans Christian Andersen", "Die schönsten Märchen", null, null, "fairy", 8, "Kinder"],
  ["Robert Louis Stevenson", "Die Schatzinsel", null, null, "sea", 2, "Abenteuer"],
  ["Robert Louis Stevenson", "Dr. Jekyll und Mr. Hyde", null, null, "city", 0, "Klassiker"],
  ["H. G. Wells", "Die Zeitmaschine", null, null, "space", 5, "Science-Fiction"],
  ["H. G. Wells", "Der Krieg der Welten", null, null, "space", 8, "Science-Fiction"],
  ["Jane Austen", "Stolz und Vorurteil", null, null, "rose", 6, "Klassiker"],
  ["Jane Austen", "Emma", null, null, "frame", 9, "Klassiker"],
  ["Charlotte Brontë", "Jane Eyre", null, null, "mountain", 3, "Klassiker"],
  ["Charles Dickens", "Eine Weihnachtsgeschichte", null, null, "fairy", 1, "Klassiker"],
  ["Charles Dickens", "Oliver Twist", null, null, "city", 4, "Klassiker"],
  ["Leo Tolstoi", "Anna Karenina", null, null, "deco", 2, "Klassiker"],
  ["Fjodor Dostojewski", "Schuld und Sühne", null, null, "letter", 0, "Klassiker"],
  ["Lewis Carroll", "Alice im Wunderland", null, null, "fairy", 6, "Kinder"],
  ["Carlo Collodi", "Pinocchio", null, null, "fairy", 9, "Kinder"],
  ["Johanna Spyri", "Heidi", null, null, "mountain", 7, "Kinder"],
  ["Thomas Mann", "Buddenbrooks", null, null, "deco", 5, "Klassiker"],
  ["Thomas Mann", "Der Zauberberg", null, null, "mountain", 1, "Klassiker"],
  ["Herman Melville", "Moby Dick", null, null, "sea", 3, "Abenteuer"],
  ["Mark Twain", "Die Abenteuer des Tom Sawyer", null, null, "west", 8, "Abenteuer"],
  ["Edgar Allan Poe", "Der Untergang des Hauses Usher", null, null, "gothic", 6, "Klassiker"],
  ["Selma Lagerlöf", "Nils Holgersson", null, null, "sky", 4, "Kinder"],
].map(([author, title, series, pos, motif, palette, genre], i) => ({
  id: `b${String(i + 1).padStart(2, "0")}`, author, title, series, pos, motif, palette, genre, art: ART[title],
}));

/** The English edition titles (and author names where they differ) of the demo library. */
const EN = {
  "Eine Studie in Scharlachrot": "A Study in Scarlet", "Das Zeichen der Vier": "The Sign of the Four",
  "Der Hund der Baskervilles": "The Hound of the Baskervilles", "Das Tal der Furcht": "The Valley of Fear",
  "Reise um die Erde in 80 Tagen": "Around the World in Eighty Days", "20.000 Meilen unter dem Meer": "Twenty Thousand Leagues Under the Sea",
  "Reise zum Mittelpunkt der Erde": "Journey to the Centre of the Earth", "Die Verwandlung": "The Metamorphosis", "Der Process": "The Trial",
  "Die Leiden des jungen Werther": "The Sorrows of Young Werther", "Die Räuber": "The Robbers",
  "Der Schimmelreiter": "The Rider on the White Horse", "Der Sandmann": "The Sandman", "Kinder- und Hausmärchen": "Grimms' Fairy Tales",
  "Die schönsten Märchen": "Andersen's Fairy Tales", "Die Schatzinsel": "Treasure Island", "Dr. Jekyll und Mr. Hyde": "Dr Jekyll and Mr Hyde",
  "Die Zeitmaschine": "The Time Machine", "Der Krieg der Welten": "The War of the Worlds", "Stolz und Vorurteil": "Pride and Prejudice",
  "Eine Weihnachtsgeschichte": "A Christmas Carol", "Schuld und Sühne": "Crime and Punishment",
  "Alice im Wunderland": "Alice's Adventures in Wonderland", "Pinocchio": "The Adventures of Pinocchio", "Der Zauberberg": "The Magic Mountain",
  "Moby Dick": "Moby-Dick", "Die Abenteuer des Tom Sawyer": "The Adventures of Tom Sawyer",
  "Der Untergang des Hauses Usher": "The Fall of the House of Usher", "Nils Holgersson": "The Wonderful Adventures of Nils",
};
const EN_AUTHOR = { "Brüder Grimm": "Brothers Grimm", "Leo Tolstoi": "Leo Tolstoy", "Fjodor Dostojewski": "Fyodor Dostoevsky" };
const EN_GENRE = { Krimi: "Crime", Abenteuer: "Adventure", Klassiker: "Classics", Kinder: "Children" };
/** Written in English: these come first on the English shelf. */
const ENGLISH_AUTHORS = new Set(["Arthur Conan Doyle", "Robert Louis Stevenson", "H. G. Wells", "Jane Austen", "Charlotte Brontë",
  "Charles Dickens", "Bram Stoker", "Mary Shelley", "Herman Melville", "Mark Twain", "Edgar Allan Poe", "Lewis Carroll"]);

/** The demo library in one language. `key` stays the German title, so the demo data can name a book once for both. */
export function booksFor(lang) {
  const books = BOOKS.map((b) => lang === "en"
    ? { ...b, key: b.title, title: EN[b.title] || b.title, author: EN_AUTHOR[b.author] || b.author, genre: EN_GENRE[b.genre] || b.genre }
    : { ...b, key: b.title });
  return lang === "en" ? [...books.filter((b) => ENGLISH_AUTHORS.has(b.author)), ...books.filter((b) => !ENGLISH_AUTHORS.has(b.author))] : books;
}
