# orcd in Docker

An image for running the orc daemon on a server and connecting to it from
your computers: `orcd`, git, ssh and Claude Code, published as
`ghcr.io/alexemilberg/orc:<version>` for amd64 and arm64 with every orc
release.

## Run it

1. Copy [`compose.yaml`](compose.yaml) to the server, set the version tag to
   the release you want, and put an SSH key in `./ssh` (see
   [Git credentials](#git-credentials)).
2. Start it:

   ```bash
   docker compose up -d
   ```

3. Sign Claude Code in, once (it is kept in the `claude` volume):

   ```bash
   docker exec -it orc claude
   ```

   Follow its login, then quit it.
4. Make a token for each computer that connects:

   ```bash
   docker exec orc orcd token create laptop     # prints the token, once
   docker exec orc orcd token list
   docker exec orc orcd token revoke laptop
   ```

   Each computer connects to `http://<server>:3301` with its own token.

The daemon speaks plain HTTP and listens on every address in the container.
Publish its port on a network you trust, or put a VPN (Tailscale, WireGuard)
or a TLS reverse proxy in front. With nginx as the proxy, turn off
buffering for the event stream (`proxy_buffering off;` and a long
`proxy_read_timeout`); Caddy and Traefik need nothing extra.

## Upgrade

Change the version tag in `compose.yaml`, then:

```bash
docker compose pull && docker compose up -d
```

State lives in the volumes, so it carries over. Pin exact versions rather
than `latest`: orcd refuses a database written by a newer orcd, so an
upgrade cannot be rolled back by running the older image.

## What is where

| In the container | Holds |
| --- | --- |
| `/data` (`ORC_HOME`) | The database, chats' worktrees, logs, and projects cloned without a destination (`/data/repos`) |
| `/home/orc/.claude` (`CLAUDE_CONFIG_DIR`) | Claude Code's login and settings |
| `/home/orc/.ssh` | SSH keys and `known_hosts`, read-only |

The container runs as `orc` (uid 1000). A bind mount instead of a named
volume must be writable by that uid: `sudo chown -R 1000:1000 ./data`.

## Git credentials

Agents clone, fetch and push with the container's own credentials; git never
prompts for one.

- **SSH (recommended):** put a key (a deploy key, or one made for this server)
  and a `known_hosts` with your git host's key in `./ssh`, readable by uid
  1000:

  ```bash
  mkdir ssh && ssh-keygen -t ed25519 -N "" -f ssh/id_ed25519
  ssh-keyscan forgejo.example.com github.com > ssh/known_hosts
  sudo chown -R 1000:1000 ssh && chmod 600 ssh/id_ed25519
  ```

  Add `ssh/id_ed25519.pub` to your git host, then clone with SSH URLs.
- **HTTPS:** mount a `.gitconfig` with a credential helper and its store, for
  example `git config --global credential.helper store` with a
  `.git-credentials` file. URLs with a token in them are refused.

Agents' commits use `GIT_AUTHOR_*` and `GIT_COMMITTER_*` from the
environment (see `compose.yaml`), or a mounted `/home/orc/.gitconfig`.

## Other agents

The image includes Claude Code only. To add another agent, build on it:

```dockerfile
FROM ghcr.io/alexemilberg/orc:0.17.0
USER root
RUN curl -fsSL https://opencode.ai/install | HOME=/opt/opencode bash \
 && ln -s /opt/opencode/.opencode/bin/opencode /usr/local/bin/opencode
USER orc
```

orcd finds each agent on `PATH` (or through its `ORC_*_EXECUTABLE` variable,
see the main README).

## Build it yourself

From `rust/`:

```bash
docker build -f docker/Dockerfile -t orc .
docker buildx build -f docker/Dockerfile --platform linux/amd64,linux/arm64 -t orc .
```

`CLAUDE_CODE_VERSION` (a build argument, default `stable`) picks the Claude
Code it installs.
