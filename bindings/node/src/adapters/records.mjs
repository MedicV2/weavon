import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";

import { ResultCode, WeavonError, chunkAsync, extractAsync, inspectAsync } from "../../index.mjs";

const WHOLE_DOCUMENT_TOKENS = 2 ** 32 - 1;
const MODES = ["chunks", "document"];

async function read(input, source) {
  if (typeof input === "string" || input instanceof URL) {
    const path = input instanceof URL ? fileURLToPath(input) : input;
    return { data: await readFile(path), source: source ?? path };
  }
  if (input instanceof Blob) {
    return { data: new Uint8Array(await input.arrayBuffer()), source: source ?? input.name ?? "-" };
  }
  return { data: input, source: source ?? "-" };
}

export class AddressedDocument {
  static async read(data, { source = "-", from, mainContent = false, clean = false, cancelToken, signal } = {}) {
    const options = { mainContent, clean, cancelToken, signal };
    const inspected = await inspectAsync(data, { ...options, from, source });
    const format = from ?? inspected.format;
    const extracted = await extractAsync(data, {
      ...options,
      from: format,
      source,
      tokens: WHOLE_DOCUMENT_TOKENS,
      envelope: true,
    });
    return new AddressedDocument(data, source, format, inspected, extracted.text, options);
  }

  constructor(data, source, format, inspected, enveloped, options) {
    this.data = data;
    this.source = source;
    this.format = format;
    this.inspected = inspected;
    this.enveloped = enveloped;
    this.envelope = {
      open: enveloped.slice(0, enveloped.indexOf("\n")),
      close: enveloped.slice(enveloped.lastIndexOf("\n") + 1),
    };
    this.options = options;
  }

  addresses(start = 0, end = undefined) {
    return this.inspected.parts
      .slice(start, end)
      .filter((part) => part.address !== undefined)
      .map((part) => part.address);
  }

  metadata() {
    return {
      source: this.source,
      format: this.inspected.format,
      address: this.source,
      addresses: this.addresses(),
      revision: this.inspected.revision,
      outline: this.inspected.outline,
      untrusted_envelope: this.envelope,
    };
  }

  async record() {
    const extracted = await extractAsync(this.data, {
      ...this.options,
      from: this.format,
      source: this.source,
      tokens: WHOLE_DOCUMENT_TOKENS,
    });
    return {
      id: this.source,
      text: extracted.text,
      metadata: { ...this.metadata(), token_estimate: extracted.tokens },
    };
  }

  async chunkRecords({ maxTokens = 512, overlapTokens = 64 } = {}) {
    const chunks = await chunkAsync(this.data, { ...this.options, from: this.format, maxTokens, overlapTokens });
    return chunks.map((chunk) => {
      const addresses = this.addresses(chunk.block_start, chunk.block_end);
      const metadata = { source: this.source, format: this.inspected.format };
      if (addresses.length > 0) {
        metadata.address = addresses[0];
      }
      Object.assign(metadata, {
        addresses,
        revision: this.inspected.revision,
        heading_path: chunk.heading_path,
        chunk_index: chunk.index,
        block_start: chunk.block_start,
        block_end: chunk.block_end,
        token_estimate: chunk.token_estimate,
        document_metadata: chunk.metadata,
        untrusted_envelope: this.envelope,
      });
      return { id: `${this.source}:${chunk.index}`, text: chunk.markdown, metadata };
    });
  }
}

export async function records(input, { source, mode = "chunks", maxTokens, overlapTokens, ...options } = {}) {
  if (!MODES.includes(mode)) {
    throw new WeavonError(`mode must be "chunks" or "document", not ${JSON.stringify(mode)}.`, ResultCode.INVALID_ARG);
  }
  const found = await read(input, source);
  const document = await AddressedDocument.read(found.data, { ...options, source: found.source });
  return mode === "document" ? [await document.record()] : document.chunkRecords({ maxTokens, overlapTokens });
}
