import type { RecordInput, RecordMetadata, RecordOptions } from "./records.js";

export type { ChunkMetadata, DocumentMetadata, RecordMetadata, RecordOptions, UntrustedEnvelopeLines } from "./records.js";

/** The fields of a LangChain document. */
export interface LangChainDocument {
  pageContent: string;
  metadata: RecordMetadata;
}

/** Loads a document as one LangChain document for each chunk, or one for the whole document. */
export declare class WeavonLoader {
  constructor(input: RecordInput, options?: RecordOptions);
  load(): Promise<LangChainDocument[]>;
}
