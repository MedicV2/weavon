# Validate the Weavon MCP manifests

The [Registry manifest](server.json) starts the Model Context Protocol (MCP) server over standard input and output.
The [Docker MCP Catalog entry](docker-catalog.yaml) uses the same image.
The image runs `weavon` as its entry point. Both manifests pass `mcp` as its argument.

Only the container image belongs in `packages`.
The npm and PyPI packages provide libraries. Neither installs a server command.
The publisher metadata lists both libraries and the native binary release.
For local files, run `weavon mcp --root ./docs` or mount only the required folder at `/data` in the container.
The [agent skill](../../skills/weavon/SKILL.md) gives examples.

## Check a release

1. Match the manifest version, binding versions, release URL, and image tags to the workspace version in `Cargo.toml`.
2. Run the offline checks from the repository root. Set `WEAVON_BIN` to check the live tool list too.

```sh
WEAVON_BIN=target/debug/weavon python3 -B -m unittest discover -s packaging/mcp -v
```

3. Check `server.json` against the [Registry schema](https://static.modelcontextprotocol.io/schemas/2025-12-11/server.schema.json).
4. Before submission, check the tagged image for the matching [ownership annotation](https://modelcontextprotocol.io/registry/package-types).
   Run the image with `docker run --rm -i IMAGE mcp` and compare `tools/list` with the manifest.
5. To test the [Docker entry](https://docs.docker.com/ai/mcp-catalog-and-toolkit/cli/) in an existing local profile, run the command below.

```sh
docker mcp profile server add my-profile --server file://./packaging/mcp/docker-catalog.yaml
```

The checks submit nothing. Get the owner's approval before you submit either entry.
