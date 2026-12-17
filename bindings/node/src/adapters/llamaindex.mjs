import { records } from "./records.mjs";

const EXCLUDED_LLM_METADATA_KEYS = [
  "format",
  "addresses",
  "revision",
  "outline",
  "chunk_index",
  "block_start",
  "block_end",
  "token_estimate",
  "document_metadata",
  "untrusted_envelope",
];
const EXCLUDED_EMBED_METADATA_KEYS = ["address", ...EXCLUDED_LLM_METADATA_KEYS];

export class WeavonReader {
  constructor(options = {}) {
    this.options = options;
  }

  /** `input` is a path, a `file` URL, a Blob or bytes. */
  async loadData(input, options = {}) {
    const found = await records(input, { ...this.options, ...options });
    return found.map(({ id, text, metadata }) => ({
      text,
      metadata,
      id_: id,
      excludedEmbedMetadataKeys: [...EXCLUDED_EMBED_METADATA_KEYS],
      excludedLlmMetadataKeys: [...EXCLUDED_LLM_METADATA_KEYS],
    }));
  }
}
