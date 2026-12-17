import type { BinaryInput, CancelToken, OutlineEntry, Revision } from "../../index.js";

/** The open and close lines of the untrusted-content envelope of a document. */
export interface UntrustedEnvelopeLines {
  open: string;
  close: string;
}

/** The metadata of the record of one chunk. */
export interface ChunkMetadata {
  /** The path, the name of a File, or `-`. The `source` option changes it. */
  source: string;
  format: string;
  /** The address of the first block. Formats with no addresses, such as PDF, leave it out. */
  address?: string;
  /** The address of each block of the chunk. */
  addresses: string[];
  revision: Revision;
  /** The headings above the chunk. */
  heading_path: string[];
  chunk_index: number;
  /** The index of the first top-level block of the chunk, from 0. */
  block_start: number;
  /** The index after the last top-level block of the chunk. */
  block_end: number;
  token_estimate: number;
  /** The metadata of the document, for example `title`. */
  document_metadata: Record<string, string>;
  untrusted_envelope: UntrustedEnvelopeLines;
}

/** The metadata of the record of a whole document. */
export interface DocumentMetadata {
  source: string;
  format: string;
  /** The source name. */
  address: string;
  /** The address of each top-level block. */
  addresses: string[];
  revision: Revision;
  outline: OutlineEntry[];
  token_estimate: number;
  untrusted_envelope: UntrustedEnvelopeLines;
}

export type RecordMetadata = ChunkMetadata | DocumentMetadata;

/** The text and the metadata of one chunk or of one document. */
export interface WeavonRecord<M extends RecordMetadata = RecordMetadata> {
  /** `SOURCE:INDEX` for a chunk, and `SOURCE` for a whole document. */
  id: string;
  text: string;
  metadata: M;
}

/** The options of the adapters. */
export interface RecordOptions {
  /** The source name in the addresses. It also gives the format. */
  source?: string;
  /** The input format. The default finds it from the source name and the bytes. */
  from?: string;
  /** `chunks` gives one record for each chunk, and `document` one record. The default is `chunks`. */
  mode?: "chunks" | "document";
  /** The largest token estimate of a chunk. The default is 512. */
  maxTokens?: number;
  /** The tokens that a chunk repeats from the previous chunk. The default is 64. */
  overlapTokens?: number;
  mainContent?: boolean;
  clean?: boolean;
  cancelToken?: CancelToken;
  signal?: AbortSignal;
}

/** A path, a `file` URL, a Blob or bytes. */
export type RecordInput = string | URL | Blob | BinaryInput;

/** The options of `AddressedDocument.read`. */
export type ReadOptions = Omit<RecordOptions, "mode" | "maxTokens" | "overlapTokens">;

/** A document with the address of each top-level block and its envelope lines. */
export declare class AddressedDocument {
  /** Reads `data`, text or bytes. */
  static read(data: string | BinaryInput, options?: ReadOptions): Promise<AddressedDocument>;
  readonly source: string;
  readonly format: string;
  /** The whole document in its untrusted-content envelope. */
  readonly enveloped: string;
  readonly envelope: UntrustedEnvelopeLines;
  addresses(start?: number, end?: number): string[];
  metadata(): Omit<DocumentMetadata, "token_estimate">;
  record(): Promise<WeavonRecord<DocumentMetadata>>;
  chunkRecords(options?: { maxTokens?: number; overlapTokens?: number }): Promise<WeavonRecord<ChunkMetadata>[]>;
}

/** Returns one record for each chunk, or one record for the whole document. */
export declare function records(input: RecordInput, options?: RecordOptions): Promise<WeavonRecord[]>;
