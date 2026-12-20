# Deploy M³ on AWS Tokyo (`ap-northeast-1`)

Japanese spot venues cluster in Tokyo. An EC2 or Lightsail instance in
`ap-northeast-1` typically sees **1–3 ms** public REST/WebSocket latency to
Binance Japan, GMO Coin, bitbank, and Coincheck. Keep the Command Deck on
loopback and reach it through an SSH tunnel or Tailscale. Do **not** publish
an unauthenticated live-trading port to the public internet.

## 1. Launch the instance

1. Create an Ubuntu 24.04 EC2 (`t3.small` or larger) or Lightsail instance in
   **Asia Pacific (Tokyo) `ap-northeast-1`**.
2. Attach a security group that allows **SSH (22) from your IP only**.
   Leave 8080 closed to the internet.
3. Allocate enough disk for the SQLite history (`/var/lib/m3` or `/data`).

## 2. Install the binary

```bash
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libssl-dev ca-certificates git
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

git clone https://github.com/vkod/jp-arb-rust.git
cd jp-arb-rust
cargo build --release
```

Or build the production image:

```bash
docker build -t m3:latest .
docker run --rm -p 127.0.0.1:8080:8080 -v m3-data:/data m3:latest
```

The image listens on `0.0.0.0:8080` **inside** the container and stores SQLite
at `/data/jp-arb.sqlite`. Publish that port only on localhost or a private
overlay.

## 3. systemd service

```bash
sudo useradd --system --home /var/lib/m3 --create-home --shell /usr/sbin/nologin m3
sudo mkdir -p /opt/m3 /var/lib/m3 /etc/m3
sudo cp target/release/jp-arb-rust /opt/m3/jp-arb-rust
sudo cp deploy/m3.service /etc/systemd/system/m3.service
sudo cp .env.example /etc/m3/.env
sudo chmod 600 /etc/m3/.env
# edit /etc/m3/.env with trade-only API keys if you intend to arm live later
sudo chown -R m3:m3 /var/lib/m3 /opt/m3
sudo systemctl daemon-reload
sudo systemctl enable --now m3
```

The unit reads `/etc/m3/.env`, binds `127.0.0.1:8080`, and writes SQLite to
`/var/lib/m3/jp-arb.sqlite`. The process still boots **DISARMED**.

## 4. Open the dashboard privately

SSH tunnel from your laptop:

```bash
ssh -L 8080:127.0.0.1:8080 ubuntu@<tokyo-instance>
```

Then browse [http://127.0.0.1:8080](http://127.0.0.1:8080).

Tailscale alternative:

```bash
curl -fsSL https://tailscale.com/install.sh | sh
sudo tailscale up
# from a device on the same tailnet:
# http://<instance-tailscale-ip>:8080  only if you also bind a private interface
```

Prefer the SSH tunnel, or bind the dashboard to the Tailscale address only.
Never attach a public 8080 listener, and never put the live arm / kill
endpoints on an unauthenticated public port.

## 5. Operate

- Paper / demo: `sudo systemctl status m3` and the tunneled dashboard.
- Live: start with `--live` only after keys are in `/etc/m3/.env`, then arm
  from the UI with `ARM_LIVE`.
- Logs: `journalctl -u m3 -f`.
