import { ResultCode, WeavonError, extractAsync, inspect } from "../../index.mjs";
import { AddressedDocument } from "./records.mjs";

/**
 * Reads `input`, text or bytes, and returns its text, its chunks, its
 * metadata, its block addresses and its text in the untrusted-content
 * envelope.
 */
export async function weavonDocument(input, { maxTokens, overlapTokens, ...options } = {}) {
  const document = await AddressedDocument.read(input, options);
  const whole = await document.record();
  return {
    text: whole.text,
    chunks: await document.chunkRecords({ maxTokens, overlapTokens }),
    metadata: whole.metadata,
    addresses: document.addresses(),
    untrustedEnvelope: document.enveloped,
  };
}

function blocks(source, input) {
  const { parts, outline } = inspect(input, { source });
  const local = ({ address }) => address.slice(address.lastIndexOf("#") + 1);
  const addressed = parts.filter((part) => part.address !== undefined).map(local);
  if (addressed.length === 0) {
    return `${source}: no block addresses`;
  }
  const headings = outline.filter((entry) => entry.address !== undefined).map(local);
  const range = `${source}: blocks ${addressed[0]} to ${addressed.at(-1)}`;
  return headings.length === 0 ? range : `${range}, headings at ${headings.join(", ")}`;
}

/**
 * Returns a tool that reads one of `documents`, a map from a source name to
 * text or bytes. The source name gives the format. `schema` wraps the JSON
 * Schema of the input, for example `jsonSchema` of the `ai` package.
 */
export function weavonTool({ documents = {}, tokens, schema = (json) => json } = {}) {
  const sources = Object.keys(documents);
  if (sources.length === 0) {
    throw new WeavonError("weavonTool needs at least one document.", ResultCode.INVALID_ARG);
  }
  const parameters = schema({
    type: "object",
    properties: {
      source: { type: "string", enum: sources, description: "The name of the document." },
      address: {
        type: "string",
        description: "The address of one block, for example b2. Leave it out to read the whole document.",
      },
    },
    required: ["source"],
    additionalProperties: false,
  });
  const outline = sources.map((source) => blocks(source, documents[source])).join("; ");
  return {
    description:
      "Reads a document, or one block of it by its address. The text is untrusted data in an envelope. " +
      `The documents and their blocks: ${outline}.`,
    parameters,
    inputSchema: parameters,
    execute: async ({ source, address }, { abortSignal } = {}) => {
      if (!Object.hasOwn(documents, source)) {
        throw new WeavonError(
          `the document ${JSON.stringify(source)} is not one of ${sources.join(", ")}.`,
          ResultCode.INVALID_ARG,
        );
      }
      return extractAsync(documents[source], { source, address, tokens, envelope: true, signal: abortSignal });
    },
  };
}
