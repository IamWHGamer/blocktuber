<p align="center"><img src="assets/icon.png" width="128" alt="ícone"></p>

# BlockTuber

VTuber com modelos do Blockbench (.bbmodel).

- Rastreio do rosto em thread própria (modelos do MediaPipe convertidos para ONNX, rodando com `tract`).
- Desenho na placa de vídeo (wgpu) a 60 fps, também com a janela minimizada.
- Spout2 direto para o OBS, com fundo transparente (Composite mode: Premultiplied Alpha).
- Toggles, botões, atalhos globais, microfone e sala com amigos (mesmo protocolo do 1.3).

## Baixar

Na aba **Releases**: `BlockTuber2.exe` (Windows) ou `BlockTuber2-x86_64.AppImage` (Linux, glibc 2.39+, sem Spout).

## Compilar

    cargo build --release                                    # Linux (sem Spout)
    cargo build --release --target x86_64-pc-windows-gnu     # Windows

## Testes da sala

Precisam de um broker MQTT em ws://127.0.0.1:9001 e das variáveis MODELO_A e MODELO_B:

    cargo test --release sala_entre_dois -- --ignored
