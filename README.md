<div align="center">

# Mental

**Voz, vídeo, transmissão de tela e conversa — como o Discord, feito em Rust.**

Web · Windows · Linux · Android · um único servidor que você mesmo hospeda.

</div>

---

## O que é

Mental é uma plataforma de comunicação em tempo real, com a mesma ideia do Discord,
escrita inteiramente em **Rust**: o servidor, a interface (WebAssembly) e os apps nativos.
A mesma interface roda no navegador, no computador (via Tauri) e no celular.

- **Chamadas de voz** em grupo com cancelamento de eco, supressão de ruído e porta de
  ruído (noise gate), medição de qualidade e **apertar para falar**.
- **Vídeo** (câmera) e **transmissão de tela** em alta definição, com áudio da tela,
  escolha de resolução/quadros e um modo "assistir" por pessoa (só recebe o vídeo de
  quem você está vendo — economiza banda).
- **Servidores, categorias e canais** (texto e voz), com **cargos**, permissões por
  canal, moderação, convites, registro de auditoria e emojis personalizados.
- **Conversas**: amigos, bloqueios, mensagens diretas e grupos.
- **Mensagens** com markdown, respostas, reações, fixar, enquetes, busca e anexos.
- **Contas** com senha + **autenticação em duas etapas (TOTP)** e gerenciamento de sessões.
- Tema claro/escuro/preto puro, layout responsivo (funciona bem no celular), tudo em
  **português do Brasil**.

## Como funciona (arquitetura)

```
            navegador / app Tauri (mesma interface WASM)
                           │  HTTP + WebSocket (gateway)
                           ▼
┌──────────────────────────────────────────────────────────┐
│  mental-server (axum)                                      │
│   • contas, servidores, canais, mensagens (SQLite + FTS5) │
│   • gateway de eventos em tempo real (WebSocket)          │
│   • SFU próprio de mídia (str0m) em uma thread, 1 socket  │
└──────────────────────────────────────────────────────────┘
                           ▲
                           │  WebRTC (SRTP/UDP)
            publicar  ◄────┴────►  receber
```

- **`crates/protocol`** — tipos compartilhados entre servidor e interface.
- **`crates/server`** — API HTTP (axum), banco em SQLite (rusqlite, com busca FTS5),
  gateway WebSocket e um **SFU** (Selective Forwarding Unit) próprio sobre
  [`str0m`](https://github.com/algesten/str0m). Cada participante usa duas conexões
  WebRTC: uma para **publicar** (seu microfone/câmera/tela) e outra para **receber**.
  O vídeo de tela só é encaminhado depois que alguém pede para **assistir**; câmeras
  são assistidas automaticamente.
- **`crates/web`** — interface em [Leptos](https://leptos.dev) compilada para
  WebAssembly com [Trunk](https://trunkrs.dev). É uma PWA (dá para instalar).
- **`app/`** — empacotamento nativo com [Tauri 2](https://v2.tauri.app) para Windows,
  Linux e Android: bandeja, atalhos globais (apertar para falar com a janela atrás),
  notificações do sistema, instância única, iniciar com o sistema e, no Android,
  captura de tela nativa (MediaProjection).

## Rodando o servidor

Pré-requisitos: **Rust** (estável) com o alvo `wasm32-unknown-unknown`, e **Trunk**.

```bash
rustup target add wasm32-unknown-unknown
cargo install --locked trunk

# 1. compile a interface
cd crates/web && trunk build --release && cd ../..

# 2. rode o servidor apontando para a interface compilada
MENTAL_WEB_DIR=crates/web/dist \
MENTAL_PUBLIC_IP=SEU_IP_NA_REDE \
cargo run --release -p mental-server
```

Abra `http://SEU_IP:7700`. Crie a primeira conta e um servidor.

> **Microfone fora do `localhost`:** navegadores só liberam microfone/câmera em
> `https://` ou em `http://localhost`. Para usar pela rede local no navegador, coloque
> o servidor atrás de um proxy com HTTPS (Caddy/nginx) ou use o **app de desktop**, que
> não tem essa restrição.

### Variáveis de ambiente

| Variável | Padrão | Para quê |
|---|---|---|
| `MENTAL_BIND` | `0.0.0.0:7700` | endereço HTTP |
| `MENTAL_MEDIA_PORT` | `7701` | porta **UDP** de voz e vídeo |
| `MENTAL_PUBLIC_IP` | IP da rede local | IP anunciado aos clientes para a mídia |
| `MENTAL_DATA_DIR` | `./data` | banco de dados e anexos |
| `MENTAL_WEB_DIR` | — | pasta da interface compilada (`crates/web/dist`) |
| `MENTAL_MAX_UPLOAD_MB` | `50` | limite de anexo |
| `MENTAL_REGISTRATION` | `open` | `closed` fecha novos cadastros |
| `MENTAL_STUN` | — | URLs STUN (separadas por vírgula) |
| `MENTAL_TURN` / `_USER` / `_PASS` | — | servidor TURN (NAT difícil) |

A porta **UDP** de mídia precisa estar liberada no firewall, além da porta HTTP.

## Rodando com Docker

```bash
MENTAL_PUBLIC_IP=SEU_IP docker compose up --build
```

Isso compila a interface e o servidor e sobe tudo, com os dados num volume. Veja
`docker-compose.yml` para as opções (TURN, limite de upload, fechar cadastros).
Para instalar como serviço nativo no Linux, use `deploy/mental.service`.

## App de desktop (Windows e Linux)

```bash
cd crates/web && trunk build --release && cd ../..   # a interface primeiro
cargo install tauri-cli --version "^2" --locked
cd app && cargo tauri build
```

Gera os instaladores em `target/release/bundle/` (`.msi`/`.exe` no Windows,
`.deb`/`.AppImage` no Linux). Para desenvolvimento: `cargo tauri dev`.

> No Linux, o Tauri usa o WebKitGTK, que em algumas distribuições não traz WebRTC
> completo. Se a chamada não conectar, abra a versão web num navegador baseado em
> Chromium. O caminho recomendado no Linux é rodar o servidor e acessar pelo navegador.

## App Android

Precisa do SDK e NDK do Android (`ANDROID_HOME`, `NDK_HOME`).

```bash
cd crates/web && trunk build --release && cd ../..
cd app
cargo tauri android init
cargo tauri android build --apk
```

O APK sai em `app/gen/android/app/build/outputs/apk/`.

## Testes

```bash
cargo test                 # unidade + integração (API) + ponta-a-ponta do SFU
```

Há também um **teste de ponta a ponta de verdade** em `scripts/e2e/`, que sobe dois
Chromes reais e exercita cadastro, convite, mensagens, voz (com áudio fluindo mesmo),
câmera, transmissão de tela, mudo e o layout móvel, via CDP:

```bash
# com o servidor no ar em http://SEU_IP:7700 e MENTAL_WEB_DIR apontando para o dist
node scripts/e2e/smoke.mjs
```

## Integração contínua

`.github/workflows/ci.yml` roda `fmt`/`clippy`/`test`, compila a interface, o servidor,
os apps de desktop (Windows e Linux) e o APK do Android, publicando tudo como
artefatos. **Os binários oficiais devem sair daqui**, de uma máquina limpa — não
distribua binários compilados localmente.

## Licença

MIT. Marca, nome, ícones e sons são próprios do Mental.
