# Como fazer um modelo para o BlockTuber

Abra o `BASE.bbmodel` no Blockbench, mexa à vontade, salve com outro nome nesta pasta e clique em **Recarregar modelo** no app. O app não lê configuração nenhuma: tudo é decidido pelo **nome das animações**.

## Qualquer .bbmodel abre

Cubos, **meshes** e **armature** (esqueleto com pesos) do Blockbench 4 e 5 funcionam. Não precisa de nenhuma animação:

- Um grupo (ou osso) chamado `head` / `cabeça` acompanha o seu rosto; sem ele, o modelo inteiro acompanha.
- `body` / `tronco` acompanha um pouco.
- `jaw` / `mandíbula` abre com a sua boca (`mouth` / `boca` estica).
- `eye_left`, `eye_right` (ou `olho_e`, `olho_d`) fecham quando você pisca.

Os nomes estão diferentes? Escolha na aba **Rastreio → Ossos do modelo**. As animações abaixo são opcionais e deixam o resultado bem melhor.

## Regras do modelo
- O personagem olha para o **Norte** (-Z), com os pés em Y = 0.
- Grupo `head`: segue o giro da sua cabeça.
- Grupo `tronco` (com `head`, `body` e braços dentro): acompanha um pouco o corpo. Sem ele, o app usa o grupo `body`.
- Coisa que começa escondida (boca aberta, roupa, chifre): **feche o olho do grupo** no Blockbench.
- Para mostrar ou esconder numa animação, use **Scale** no grupo: `0` esconde, `1` mostra. Coloque a interpolação em **Step** para não aparecer encolhendo.

## Animações que seguem o rosto
O tempo da animação é a intensidade: **início = nada, fim = máximo**. Use 1 segundo de duração.

| Nome | O que controla |
|---|---|
| `param_mouth_open` | boca aberta (câmera ou microfone) |
| `param_smile` / `param_frown` | sorriso / boca triste |
| `param_mouth_o` | bico / boca em "O" |
| `param_tongue` | língua |
| `param_cheek_puff` | bochechas cheias |
| `param_blink_left` / `param_blink_right` | piscar cada olho |
| `param_blink` | piscar os dois (use no lugar das duas acima) |
| `param_brow_up` / `param_brow_down` | sobrancelhas |

Estas vão de um lado ao outro: **início = um lado, meio = parado, fim = outro lado**.

| Nome | Início → fim |
|---|---|
| `param_eye_x_left` / `param_eye_x_right` | cada íris: olha para a direita do personagem → esquerda |
| `param_eye_y_left` / `param_eye_y_right` | cada íris: olha para baixo → cima |
| `param_eye_x` / `param_eye_y` | as duas íris juntas (use no lugar das de cima) |
| `param_head_yaw` | cabeça para a esquerda → direita (cabelo, orelhas) |
| `param_head_pitch` | cabeça para cima → baixo |
| `param_head_roll` | inclinada para um lado → outro |

O giro da cabeça o app já faz sozinho; `param_head_*` serve para o que balança junto.

A íris não pode sair do branco: mova só a folga que existe. Se ela ocupa a altura toda do olho, achate com **Scale** em vez de mover.

## Movimento parado
`idle_qualquernome`, em **Loop**: respiração, cabelo, capa, rabo.

## Toggles (ligam e desligam)
- `toggle_Nome` → botão liga/desliga. Ex.: `toggle_Óculos`.
- `toggle_Grupo/Nome` → só um do grupo fica ligado. Ex.: `toggle_Roupas/Capuz`, `toggle_Roupas/Terno`.
- Animação parada: modo **Hold**. Animada (cauda mexendo): modo **Loop**.

### Animação de entrada (opcional)
`in_Grupo/Nome@0.5` toca quando o toggle liga. O número é o momento da troca (0 a 1): `0.5` = na metade, a roupa antiga some e a nova aparece. Sem grupo: `in_Nome@0.5`.
`out_Grupo/Nome` toca quando desliga. Numa troca dentro do mesmo grupo, a `out_` da antiga e a `in_` da nova tocam ao mesmo tempo, como no CPM.

## Botões (tocam uma vez)
`button_Nome`: acenar, pular, reverência...

## No app
**Personalizar** deixa renomear, mudar a cor, reordenar, ocultar e definir atalho (funciona mesmo com o jogo em foco).
