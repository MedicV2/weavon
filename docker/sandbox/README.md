# Add Weavon to an agent sandbox

Build from the root of the repository. The Dockerfiles copy the [Feature installer](../../devcontainer-feature/weavon/install.sh) from that build context.
It checks the SHA-256 digest of the release archive before extraction. Each image runs `weavon --version`.

```sh
docker build -f docker/sandbox/Dockerfile.e2b -t weavon-e2b .
docker run --rm weavon-e2b weavon --version
```

Replace `e2b` with the name of the target.

| Target | Use |
| --- | --- |
| `e2b` | Use the image as the base of an E2B template. It has a Python runtime and a `user` account. |
| `daytona` | Create a Daytona snapshot from the Ubuntu image. |
| `openhands` | Select the image as the base for the OpenHands runtime build. |
| `modal` | Use the Python image with `modal.Image.from_dockerfile`. Use the repository root as the context. |
| `actions-runner-images` | Use the image for a self-hosted GitHub Actions runner. It retains the runner account. |

GitHub's `actions/runner-images` project builds virtual machines.
For a Linux virtual machine, run the same installer as root during image provisioning.
The Dockerfile extends the GitHub Actions runner container.

To select another release, pass `--build-arg WEAVON_VERSION=TAG`.
By default the installer gets the checksum and the archive from the same release.
To pin a digest from a trusted source, also pass `--build-arg WEAVON_SHA256=HEX`.
Use a separate digest for each architecture.

Run `python3 -B -m unittest discover -s docker/sandbox -v` to check all five build definitions without Docker.
