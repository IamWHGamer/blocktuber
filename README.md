<p align="center"><img src="assets/icon.png" width="128" alt="ícone"></p>

# BlockTuber

VTuber com modelos do Blockbench (.bbmodel).

- Rastreio do rosto em thread própria (modelos do MediaPipe convertidos para ONNX, rodando com `tract`).
- Desenho na placa de vídeo (wgpu) a 60 fps, também com a janela minimizada.
- Spout2 direto para o OBS, com fundo transparente (Composite mode: Premultiplied Alpha).
- Toggles, botões, atalhos globais, microfone e sala com amigos (mesmo protocolo do 1.3).
- Cena em camadas: imagens e o boneco, com mover, redimensionar, esticar, girar e ordenar.
- Câmera virtual "BlockTuber" (Windows), sem precisar do OBS. Usa o filtro do [Unity Capture](https://github.com/schellingb/UnityCapture) (MIT, ver `assets/camera/LICENSE.txt`).
- Convite por link para a sala, sem digitar senha, com limite de pessoas. A página do link está em `docs/` (ligar em Settings → Pages → Deploy from a branch → `main` / `docs`).

## Baixar

Na aba **Releases**: `BlockTuber.exe` (Windows) ou `BlockTuber-x86_64.AppImage` (Linux, glibc 2.39+, sem Spout).

## Compilar

    cargo build --release                                    # Linux (sem Spout)
    cargo build --release --target x86_64-pc-windows-gnu     # Windows

