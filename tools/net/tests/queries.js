// Queries, and what Node's URLSearchParams reads in them: `node queries.js > queries.txt`. The reference reads its queries with that.
// A line has the query, a tab, and each name and value in hex, as `name=value` with spaces between.
const parts = ["&", "&", "=", "=", "+", "%", "%", "a", "b", "4", "1", "zz", "%2", "%26", "%3d", "%2B", "%25", "%20", "%41", "%C3%A9", "%c3", "%a9",
  "%ff", "%e2%82%ac", "%e2%82", "%f0%9f%98%80", "%f0%9f%98", "%ed%a0%80", "%c0%af", "%f4%90%80%80", "%00", "%EF%BB%BF", "?", ";", "[]", "/", "\"", "%7f"];
let state = 20261218;
const next = (most) => (state = (state * 48271) % 2147483647) % most;
const hex = (text) => Buffer.from(text).toString("hex");
for (let i = 0; i < 400; i++) {
  let query = Array.from({ length: 1 + next(14) }, () => parts[next(parts.length)]).join("");
  // It passes over a `?` at the start, and a caller cuts one off before.
  query = query.replace(/^\?+/, "");
  console.log(query + "\t" + [...new URLSearchParams(query)].map(([name, value]) => `${hex(name)}=${hex(value)}`).join(" "));
}
