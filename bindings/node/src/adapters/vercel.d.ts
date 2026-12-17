import type { BinaryInput, ExtractResult } from "../../index.js";
import type { ChunkMetadata, DocumentMetadata, ReadOptions, WeavonRecord } from "./records.js";

export type { ChunkMetadata, DocumentMetadata, UntrustedEnvelopeLines, WeavonRecord } from "./records.js";

/** A document for a prompt or for embeddings. */
export interface WeavonDocument {
  text: string;
  chunks: WeavonRecord<ChunkMetadata>[];
  metadata: DocumentMetadata;
  /** The address of each top-level block. */
  addresses: string[];
  /** The whole document in its untrusted-content envelope. */
  untrustedEnvelope: string;
}

/** The options of `weavonDocument`. `source` names the document in the addresses. */
export type WeavonDocumentOptions = ReadOptions & { maxTokens?: number; overlapTokens?: number };

/** Reads text or bytes. */
export declare function weavonDocument(input: string | BinaryInput, options?: WeavonDocumentOptions): Promise<WeavonDocument>;

/** The JSON Schema of the tool input. */
export interface WeavonToolJsonSchema {
  type: "object";
  properties: Record<string, unknown>;
  required: string[];
  additionalProperties: false;
}

/** The input of the tool that the model gives. */
export interface WeavonToolInput {
  /** The name of the document. */
  source: string;
  /** The address of one block, for example `b2`. The default is the whole document. */
  address?: string;
}

export interface WeavonToolOptions<S> {
  /** A map from the source name of each document that the tool reads to its text or bytes. The name gives the format. */
  documents: Record<string, string | BinaryInput>;
  /** The largest token estimate of the text. The default is 4000. */
  tokens?: number;
  /** Wraps the JSON Schema, for example `jsonSchema` of the `ai` package. */
  schema?: (json: WeavonToolJsonSchema) => S;
}

/** A tool for `generateText` and `streamText` of the AI SDK. */
export interface WeavonTool<S> {
  description: string;
  /** The input schema (AI SDK 4). */
  parameters: S;
  /** The input schema (AI SDK 5). */
  inputSchema: S;
  /** Returns the text in the untrusted-content envelope. `abortSignal` stops the call. */
  execute(input: WeavonToolInput, options?: { abortSignal?: AbortSignal }): Promise<ExtractResult>;
}

/** Returns a tool that reads a document, or one block of it, in the untrusted-content envelope. */
export declare function weavonTool<S = WeavonToolJsonSchema>(options: WeavonToolOptions<S>): WeavonTool<S>;
