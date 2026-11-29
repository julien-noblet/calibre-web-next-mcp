# K3s Deployment & Client Configuration Guide

This guide explains how to deploy `calibre-web-next-mcp` on K3s in the `calibre` namespace alongside **Calibre-Web-NextGen** (`calibre-web-automated:8083`) and **Shelfmark** (`calibre-book-downloader:8084`), and how to connect local (`stdio`) and remote (Streamable HTTP) MCP clients.

## Pre-built OCI Images (GHCR)

Multi-architecture images (`linux/amd64` and `linux/arm64`) are published automatically by GitHub Actions (`.github/workflows/release.yml`) to GitHub Container Registry:

```text
ghcr.io/julien-noblet/calibre-web-next-mcp
```

| Trigger | Published Tags |
| --- | --- |
| Release tag `vX.Y.Z` | `X.Y.Z`, `X.Y`, `X`, `latest` (non-prereleases only), `sha-<commit>` |
| Push to `main` | `main`, `sha-<commit>` |
| Manual `workflow_dispatch` | `<branch>`, `sha-<commit>` |

The runtime image is built on `gcr.io/distroless/cc-debian12:nonroot` (UID/GID `65532`) and defaults to:
- `MCP_TRANSPORT=http`
- `MCP_HTTP_BIND=0.0.0.0:8080`
- `RUST_LOG=info`

## Cluster Architecture

```text
Remote MCP Client (IDE / Agent)
   │  HTTPS + Authorization: Bearer <MCP_AUTH_TOKEN>
   ▼
Ingress / Tailscale / Port-Forward
   │
   ▼
Service: calibre-web-next-mcp.calibre.svc.cluster.local:8080
   │  /mcp     (Streamable HTTP, bearer-protected)
   │  /healthz (unauthenticated liveness/readiness probe)
   ▼
Deployment: calibre-web-next-mcp (namespace: calibre)
   ├──▶ http://calibre-web-automated.calibre.svc.cluster.local:8083   (CWNG)
   └──▶ http://calibre-book-downloader.calibre.svc.cluster.local:8084 (Shelfmark)
```

## Quick Start with Kustomize (`deploy/k3s/`)

Ready-to-adapt Kustomize manifests live in [`deploy/k3s/`](../deploy/k3s/):

- [`deploy/k3s/kustomization.yaml`](../deploy/k3s/kustomization.yaml) — Kustomize entrypoint targeting the `calibre` namespace
- [`deploy/k3s/deployment.yaml`](../deploy/k3s/deployment.yaml) — Hardened non-root Deployment (`readOnlyRootFilesystem`, dropped capabilities, `/healthz` probes, resource requests/limits)
- [`deploy/k3s/service.yaml`](../deploy/k3s/service.yaml) — `ClusterIP` Service on port `8080`
- [`deploy/k3s/secret.example.yaml`](../deploy/k3s/secret.example.yaml) — Template Secret for `MCP_AUTH_TOKEN`, CWNG credentials, and `SHELFMARK_API_KEY`

### 1. Preview the rendered manifests

```bash
kubectl kustomize deploy/k3s
```

### 2. Create the Secret (never commit plaintext secrets)

Generate a strong bearer token for `/mcp`:

```bash
openssl rand -hex 32
```

For quick manual testing (outside GitOps), create the Secret imperatively in the `calibre` namespace and remove `secret.example.yaml` from `kustomization.yaml`:

```bash
kubectl -n calibre create secret generic calibre-web-next-mcp-secret \
  --from-literal=MCP_AUTH_TOKEN="$(openssl rand -hex 32)" \
  --from-literal=CWNG_USERNAME="your-cwng-user" \
  --from-literal=CWNG_PASSWORD="your-cwng-password" \
  --from-literal=SHELFMARK_API_KEY="your-shelfmark-api-key"
```

### 3. Apply and verify

```bash
kubectl apply -k deploy/k3s
kubectl -n calibre rollout status deployment/calibre-web-next-mcp
kubectl -n calibre logs -l app.kubernetes.io/name=calibre-web-next-mcp
```

Verify `/healthz` from inside the cluster or via `port-forward`:

```bash
kubectl -n calibre port-forward svc/calibre-web-next-mcp 8080:8080
curl -s http://127.0.0.1:8080/healthz
```

## Secret Management in GitOps (ArgoCD / Flux)

In a GitOps repository, do **not** commit `deploy/k3s/secret.example.yaml` with real credentials. Replace it with one of the following:

### Option A: Bitnami SealedSecrets (`kubeseal`)

```bash
kubectl -n calibre create secret generic calibre-web-next-mcp-secret \
  --dry-run=client -o yaml \
  --from-literal=MCP_AUTH_TOKEN="<token>" \
  --from-literal=CWNG_USERNAME="<user>" \
  --from-literal=CWNG_PASSWORD="<pass>" \
  --from-literal=SHELFMARK_API_KEY="<key>" \
  | kubeseal --format yaml > deploy/k3s/sealed-secret.yaml
```

Then replace `secret.example.yaml` with `sealed-secret.yaml` in `deploy/k3s/kustomization.yaml`.

### Option B: External Secrets Operator (`ExternalSecret`)

```yaml
apiVersion: external-secrets.io/v1beta1
kind: ExternalSecret
metadata:
  name: calibre-web-next-mcp-secret
  namespace: calibre
spec:
  refreshInterval: 1h
  secretStoreRef:
    name: cluster-secret-store
    kind: ClusterSecretStore
  target:
    name: calibre-web-next-mcp-secret
    creationPolicy: Owner
  data:
    - secretKey: MCP_AUTH_TOKEN
      remoteRef:
        key: calibre/mcp
        property: auth_token
    - secretKey: CWNG_USERNAME
      remoteRef:
        key: calibre/cwng
        property: username
    - secretKey: CWNG_PASSWORD
      remoteRef:
        key: calibre/cwng
        property: password
    - secretKey: SHELFMARK_API_KEY
      remoteRef:
        key: calibre/shelfmark
        property: api_key
```

### Option C: SOPS

Encrypt `secret.yaml` with `sops --encrypt --in-place secret.yaml` (using `age` or KMS) and decrypt via your GitOps controller's SOPS plugin (e.g. `ksops` in ArgoCD or Flux's built-in SOPS decryption).

## Exposing `/mcp` Safely

### Local / Ad-hoc Access (`kubectl port-forward`)

```bash
kubectl -n calibre port-forward svc/calibre-web-next-mcp 8080:8080
```

Your MCP endpoint is then reachable at `http://127.0.0.1:8080/mcp`.

### Kubernetes `Ingress` (K3s Traefik + TLS)

When exposing the service over HTTPS (ideally on a private Tailnet/VPN or behind TLS with a strong `MCP_AUTH_TOKEN`), expose only `/mcp` if you want `/healthz` kept cluster-internal:

```yaml
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: calibre-web-next-mcp
  namespace: calibre
  annotations:
    cert-manager.io/cluster-issuer: letsencrypt-prod
spec:
  ingressClassName: traefik
  tls:
    - hosts:
        - calibre-mcp.example.com
      secretName: calibre-web-next-mcp-tls
  rules:
    - host: calibre-mcp.example.com
      http:
        paths:
          - path: /mcp
            pathType: Prefix
            backend:
              service:
                name: calibre-web-next-mcp
                port:
                  name: http
```

> **DNS rebinding protection (`MCP_ALLOWED_HOSTS`)**: By default, `rmcp`'s Streamable HTTP transport only accepts loopback `Host` headers (`localhost`, `127.0.0.1`, `::1`) and returns `403 Forbidden: Host header is not allowed` for external Ingress, LAN IP, or ClusterIP hostnames. When serving `/mcp` behind Traefik or inside K3s, set `MCP_ALLOWED_HOSTS` on the Deployment to a comma-separated list of permitted hostnames, `host:port` authorities, IP literals, and/or IPv4/IPv6 CIDRs (for example `calibre-mcp.local,calibre-web-next-mcp.calibre.svc.cluster.local,192.168.1.0/24,10.42.0.0/16,10.43.0.0/16,10.44.0.0/16`).
>
> - Bare hostnames/IPs (e.g. `calibre-mcp.local`) and IPv4/IPv6 CIDRs (e.g. `192.168.1.0/24`, `10.43.0.0/16`, `fd00::/8`) match requests with or without an explicit port (`calibre-mcp.local`, `192.168.1.150:8080`, `[fd12::1]:8080`).
> - `host:port` entries (e.g. `calibre-mcp.example.com:8443`) match only that exact port.
> - Loopback hosts (`localhost`, `127.0.0.1`, `::1`) remain permitted alongside explicit entries so `kubectl port-forward` keeps working.
> - Set `MCP_ALLOWED_HOSTS=*` only if you want to disable `Host` allow-list checking completely (not recommended for public deployments).

> **Security note**: Always set `MCP_AUTH_TOKEN` when running in `http` mode. Requests to `/mcp` without a matching `Authorization: Bearer <token>` header are rejected with `401 Unauthorized` using constant-time token comparison. `/healthz` remains unauthenticated for Kubernetes probes and exposes only service liveness/configuration booleans (never secrets).

## Client Configuration Examples

### Remote Streamable HTTP (K3s Deployment)

#### Antigravity / Generic Streamable HTTP MCP Client

```json
{
  "mcpServers": {
    "calibre-web-next": {
      "serverUrl": "https://calibre-mcp.example.com/mcp",
      "headers": {
        "Authorization": "Bearer replace-with-strong-random-token"
      }
    }
  }
}
```

> Some MCP clients use `"url"` instead of `"serverUrl"` (and `"type": "http"` or `"type": "streamable-http"`). Adjust the key name to match your client's schema.

### Local `stdio` (Binary or Container)

#### Claude Desktop (`claude_desktop_config.json`)

```json
{
  "mcpServers": {
    "calibre-web-next": {
      "command": "/usr/local/bin/calibre-web-next-mcp",
      "args": ["--transport", "stdio"],
      "env": {
        "CWNG_URL": "http://localhost:8083",
        "CWNG_USERNAME": "admin",
        "CWNG_PASSWORD": "changeme",
        "SHELFMARK_URL": "http://localhost:8084",
        "SHELFMARK_API_KEY": "your-shelfmark-api-key"
      }
    }
  }
}
```

#### Local `stdio` via GHCR Container (no Rust toolchain required)

```json
{
  "mcpServers": {
    "calibre-web-next": {
      "command": "docker",
      "args": [
        "run",
        "--rm",
        "-i",
        "-e", "MCP_TRANSPORT=stdio",
        "-e", "CWNG_URL=http://host.docker.internal:8083",
        "-e", "CWNG_USERNAME=admin",
        "-e", "CWNG_PASSWORD=changeme",
        "-e", "SHELFMARK_URL=http://host.docker.internal:8084",
        "-e", "SHELFMARK_API_KEY=your-shelfmark-api-key",
        "ghcr.io/julien-noblet/calibre-web-next-mcp:latest"
      ]
    }
  }
}
```

> Logs are always written to `stderr`, keeping `stdout` clean for `stdio` JSON-RPC framing.
