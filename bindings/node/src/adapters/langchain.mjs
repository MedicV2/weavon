import { records } from "./records.mjs";

export class WeavonLoader {
  /** `input` is a path, a `file` URL, a Blob or bytes. */
  constructor(input, options = {}) {
    this.input = input;
    this.options = options;
  }

  async load() {
    const found = await records(this.input, this.options);
    return found.map(({ text, metadata }) => ({ pageContent: text, metadata }));
  }
}
