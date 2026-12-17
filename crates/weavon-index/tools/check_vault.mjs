import { readFileSync } from "node:fs";
import path from "node:path";
import vm from "node:vm";

const dir = process.argv[2];
if (!dir) {
  console.error("usage: node check_vault.mjs VAULT_DIR");
  process.exit(2);
}
const read = (name) => readFileSync(path.join(dir, name), "utf8");

async function checkQueries(queries) {
  const context = vm.createContext({ TextEncoder });
  vm.runInContext("var window = globalThis;", context);
  vm.runInContext(read("data/meta.js"), context, { filename: "meta.js" });
  vm.runInContext(read("vault.js"), context, { filename: "vault.js" });
  const shards = new Map();
  context.WEAVON_VAULT_SHARD = (number, terms) => shards.set(number, terms);
  const load = async (number) => {
    if (!shards.has(number)) {
      const name = `data/s/${String(number).padStart(4, "0")}.js`;
      vm.runInContext(read(name), context, { filename: name });
    }
    return shards.get(number);
  };
  const meta = context.WEAVON_VAULT_META;
  let right = 0;
  for (const { query, paths } of queries) {
    const results = await context.WeavonVault.search(query, meta, load);
    const found = results.map((result) => result.path).sort();
    if (JSON.stringify(found) === JSON.stringify(paths)) {
      right += 1;
    } else {
      console.error(`${JSON.stringify(query)}: found ${found.length}, expected ${paths.length}`);
    }
  }
  console.log(`vault.js: ${right}/${queries.length} queries give the expected documents (${shards.size} of ${meta.shards} shards loaded)`);
  return right === queries.length;
}

function element(tag, page) {
  return {
    tag, children: [], textContent: "", value: "", className: "", href: "", src: "",
    append(...children) { this.children.push(...children); },
    replaceChildren() { this.children = []; },
    appendChild(child) {
      this.children.push(child);
      if (child.tag === "script") {
        vm.runInContext(read(child.src), page, { filename: child.src });
      }
    },
  };
}

async function checkPage({ query, paths }) {
  const page = vm.createContext({ TextEncoder, URLSearchParams });
  const ids = {};
  page.location = { search: `?q=${encodeURIComponent(query)}` };
  page.document = {
    head: element("head", page),
    getElementById: (id) => (ids[id] ??= element(id, page)),
    createElement: (tag) => element(tag, page),
  };
  vm.runInContext("var window = globalThis;", page);
  vm.runInContext(read("data/meta.js"), page, { filename: "meta.js" });
  vm.runInContext(read("vault.js"), page, { filename: "vault.js" });
  await new Promise((resolve) => setTimeout(resolve, 100));
  const items = ids.results.children;
  const first = items[0]?.children[0];
  console.log(`page: ${JSON.stringify(query)} shows "${ids.status.textContent}", ${items.length} items, first link ${first?.href} "${first?.textContent}"`);
  return ids.q.value === query
    && ids.status.textContent === `${paths.length} document${paths.length === 1 ? "" : "s"}`
    && items.length === Math.min(paths.length, 50)
    && /^docs\/\d{5}\.html#k\d+$/.test(first?.href ?? "");
}

const queries = JSON.parse(read("queries.json"));
const queriesRight = await checkQueries(queries);
const pageRight = await checkPage(queries[0]);
process.exit(queriesRight && pageRight ? 0 : 1);
