import type { RecordInput, RecordMetadata, RecordOptions } from "./records.js";

export type { ChunkMetadata, DocumentMetadata, RecordMetadata, RecordOptions, UntrustedEnvelopeLines } from "./records.js";

/** The fields of a LlamaIndex document. */
export interface LlamaIndexDocument {
  text: string;
  metadata: RecordMetadata;
  id_: string;
  /** The metadata that the embeddings leave out. */
  excludedEmbedMetadataKeys: string[];
  /** The metadata that the text for the language model leaves out. */
  excludedLlmMetadataKeys: string[];
}

/** Reads one LlamaIndex document for each chunk, or one for the whole document. */
export declare class WeavonReader {
  constructor(options?: RecordOptions);
  loadData(input: RecordInput, options?: RecordOptions): Promise<LlamaIndexDocument[]>;
}
