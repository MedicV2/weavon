(function () {
  "use strict";

  var meta = globalThis.WEAVON_VAULT_META;
  var loaded = {};
  var waiting = {};
  var LETTER_OR_NUMBER = /[\p{L}\p{N}]/u;
  var MARK = /\p{M}/u;
  var CJK = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}\p{Script=Bopomofo}\p{Script=Thai}\p{Script=Lao}\p{Script=Myanmar}\p{Script=Khmer}]/u;
  var encoder = new TextEncoder();
  var FNV_OFFSET_BASIS = 0x811c9dc5;
  var FNV_PRIME = 0x01000193;

  globalThis.WEAVON_VAULT_SHARD = function (number, terms) {
    loaded[number] = terms;
    (waiting[number] || []).forEach(function (done) { done(terms); });
    delete waiting[number];
  };

  function fold(text, meta) {
    var out = "";
    for (var c of text) {
      if (c.charCodeAt(0) < 128) {
        out += c.toLowerCase();
      } else if (Object.prototype.hasOwnProperty.call(meta.fold, c)) {
        out += meta.fold[c];
      } else {
        out += c.normalize("NFKC").toLowerCase();
      }
    }
    return out.normalize("NFC");
  }

  function classOf(c, meta) {
    if (c.charCodeAt(0) < 128) {
      return /[0-9a-z]/.test(c) ? "w" : "g";
    }
    if (Object.prototype.hasOwnProperty.call(meta.classes, c)) {
      return meta.classes[c];
    }
    if (CJK.test(c)) {
      return "c";
    }
    if (MARK.test(c)) {
      return "m";
    }
    return LETTER_OR_NUMBER.test(c) ? "w" : "g";
  }

  function terms(query, meta) {
    var out = [];
    var word = "";
    var run = [];
    function flushWord() {
      if (word !== "" && encoder.encode(word).length <= meta.maxTokenBytes) {
        out.push(word);
      }
      word = "";
    }
    function flushRun() {
      if (run.length === 1) {
        out.push(run[0]);
      }
      for (var i = 0; i + 1 < run.length; i++) {
        out.push(run[i] + run[i + 1]);
      }
      run = [];
    }
    for (var c of fold(query, meta)) {
      var kind = classOf(c, meta);
      if (kind === "w") {
        flushRun();
        word += c;
      } else if (kind === "m") {
        if (word !== "") {
          word += c;
        }
      } else if (kind === "c") {
        flushWord();
        run.push(c);
      } else {
        flushWord();
        flushRun();
      }
    }
    flushWord();
    flushRun();
    return Array.from(new Set(out));
  }

  function shardOf(term, count) {
    var hash = FNV_OFFSET_BASIS;
    for (var byte of encoder.encode(term)) {
      hash = Math.imul(hash ^ byte, FNV_PRIME) >>> 0;
    }
    return hash % count;
  }

  function loadShard(number) {
    if (loaded[number]) {
      return Promise.resolve(loaded[number]);
    }
    return new Promise(function (resolve, reject) {
      (waiting[number] = waiting[number] || []).push(resolve);
      var script = document.createElement("script");
      script.src = "data/s/" + String(number).padStart(4, "0") + ".js";
      script.onerror = function () { reject(new Error("The vault shard " + number + " is missing.")); };
      document.head.appendChild(script);
    });
  }

  async function search(query, meta, load) {
    var wanted = terms(query, meta);
    if (wanted.length === 0) {
      return [];
    }
    var lists = [];
    for (var term of wanted) {
      var shard = await load(shardOf(term, meta.shards));
      var postings = Object.prototype.hasOwnProperty.call(shard, term) ? shard[term] : [];
      if (postings.length === 0) {
        return [];
      }
      lists.push(postings);
    }
    lists.sort(function (a, b) { return a.length - b.length; });
    var total = meta.docs.length;
    var scores = new Map();
    lists[0].forEach(function ([doc, , blocks]) {
      scores.set(doc, { score: 0, block: blocks[0] });
    });
    lists.forEach(function (postings) {
      var weight = Math.log(1 + total / postings.length);
      var seen = new Set();
      postings.forEach(function ([doc, count]) {
        var entry = scores.get(doc);
        if (entry) {
          entry.score += count * weight;
          seen.add(doc);
        }
      });
      scores.forEach(function (_, doc) {
        if (!seen.has(doc)) {
          scores.delete(doc);
        }
      });
    });
    return Array.from(scores.entries())
      .sort(function (a, b) { return b[1].score - a[1].score || a[0] - b[0]; })
      .map(function (entry) {
        var doc = meta.docs[entry[0]];
        return { doc: entry[0], path: doc.path, title: doc.title, lead: doc.lead, page: doc.page, block: entry[1].block };
      });
  }

  globalThis.WeavonVault = { fold: fold, terms: terms, shardOf: shardOf, search: search };

  if (typeof document === "undefined" || !meta) {
    return;
  }

  var input = document.getElementById("q");
  var status = document.getElementById("status");
  var list = document.getElementById("results");

  function show(results, query) {
    list.replaceChildren();
    status.textContent = results.length === 0
      ? "No document holds " + query + "."
      : results.length + (results.length === 1 ? " document" : " documents");
    results.slice(0, 50).forEach(function (result) {
      var item = document.createElement("li");
      var link = document.createElement("a");
      link.href = result.page + "#k" + result.block;
      link.textContent = result.title || result.path;
      var path = document.createElement("p");
      path.className = "path";
      path.textContent = result.path;
      var lead = document.createElement("p");
      lead.textContent = result.lead;
      item.append(link, path, lead);
      list.append(item);
    });
  }

  var query = new URLSearchParams(location.search).get("q") || "";
  input.value = query;
  if (query.trim() === "") {
    status.textContent = meta.docs.length + (meta.docs.length === 1 ? " document" : " documents");
    return;
  }
  search(query, meta, loadShard).then(
    function (results) { show(results, query); },
    function (error) { status.textContent = error.message; }
  );
})();
