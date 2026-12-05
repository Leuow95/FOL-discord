# Linux

O mesmo programa, com o mesmo núcleo: a janela de abertura, a piscina de
proxies, o roteamento e o PAC são exatamente os do Windows. O que muda é como o
Discord fica sabendo do PAC, e quem cuida do serviço.

Testado no Ubuntu com GNOME e o Discord em **Snap**, e no Fedora com bspwm e o
Discord em **Flatpak**. O `.deb` oficial é coberto pelo código e pelos testes,
mas ainda não foi testado numa máquina de verdade — se você usa ele, um relato
numa issue ajuda.

## Instalar

### Com janela

Baixe o `FOL-discord-linux-x86_64.AppImage` da [página de releases](https://github.com/schacal/FOL-discord/releases/latest) e abra:

```bash
chmod +x FOL-discord-linux-x86_64.AppImage
./FOL-discord-linux-x86_64.AppImage
```

A janela é a mesma do Windows. Na primeira abertura ela instala o serviço com o
mesmo `fol-discord instalar` de baixo, reabre o Discord uma vez e liga o
**Iniciar com o PC**, que põe o ícone na bandeja quando você entra na sessão
(`~/.config/autostart/fol-discord-janela.desktop`). Fechar a janela a esconde
na bandeja; o serviço continua com ela fechada ou sem ela.

Diferenças do Windows:

- **A bandeja só tem menu.** No Linux o ícone não recebe clique; "Abrir" é o
  primeiro item do menu. O GNOME precisa da extensão *AppIndicator* para
  mostrar ícones de bandeja; KDE, XFCE, Cinnamon e barras como o polybar
  mostram sem nada.
- **Guarde o AppImage num lugar fixo.** O autostart aponta para o arquivo;
  mudou de pasta, abra de novo e ele se corrige.
- **Atualizar** é baixar o AppImage novo, abrir e apagar o antigo. Abrir um
  AppImage de versão diferente da instalada reinstala o serviço e reabre o
  Discord uma vez.

### Só pelo terminal

Baixe o `fol-discord-linux-x86_64` da [página de releases](https://github.com/schacal/FOL-discord/releases/latest) e rode:

```bash
chmod +x fol-discord-linux-x86_64
./fol-discord-linux-x86_64 instalar
```

Ele valida os primeiros proxies, reabre o Discord pelo caminho novo e pronto.
Depois disso, é só abrir o Discord pelo menu, como sempre.

**Não precisa** de root, `sudo`, VPN nem conta. Nada fora do seu `$HOME` muda.

<details>
<summary>Compilar do código</summary>

<br>

```bash
cargo build --release
./target/release/fol-discord instalar
```

O binário só depende da glibc. Compilado numa distribuição nova ele pede a glibc
dela; o da release é compilado no Ubuntu 22.04 para abrir também nas mais
antigas.

</details>

### Conferindo o arquivo

```bash
sha256sum fol-discord-linux-x86_64 FOL-discord-linux-x86_64.AppImage
```

Compare com o `SHA256SUMS-linux.txt` da mesma release. Com o GitHub CLI dá para
ir além e provar que o arquivo saiu deste repositório:

```bash
gh attestation verify fol-discord-linux-x86_64 --repo schacal/FOL-discord
```

## O desenho

No Windows, o PAC vai para o proxy automático do sistema, e todo programa o lê.
No Linux não há um proxy global que valha para todo mundo — e mexer no do GNOME
mudaria o caminho de tudo, não só do Discord. Então o PAC é entregue **só ao
Discord**, pela linha de comando do Chromium:

```
--proxy-pac-url=http://127.0.0.1:9251/proxy.pac
```

Quem acrescenta essa opção é o atalho do menu. A instalação copia o atalho do
Discord para `~/.local/share/applications/`, com o mesmo nome, trocando só a
linha `Exec`:

```ini
# o original, do pacote
Exec=/snap/bin/discord --url -- %u
# a cópia no seu $HOME, que tem prioridade sobre o original
Exec=/home/voce/.local/bin/fol-discord abrir-discord -- /snap/bin/discord --url -- %u
```

```mermaid
flowchart LR
    M[menu / atalho] --> A[fol-discord abrir-discord]
    A -->|avisa pelo socket| S[serviço]
    A -->|exec com --proxy-pac-url| D[Discord]
    D -->|PAC| S
    S -->|na abertura| E[proxy estrangeiro]
    S -->|depois| I[(internet)]
    E --> I
```

O `abrir-discord` faz três coisas antes de virar o Discord:

1. **Avisa o serviço** pelo socket `$XDG_RUNTIME_DIR/fol-discord.sock`, e o
   serviço arma a janela de abertura na hora. O vigia sozinho perde essa
   corrida quando o Discord é fechado e reaberto em menos de um segundo — o
   Discord fala com o `discord.com` antes de o vigia notar que ele nasceu.
   Se já há um Discord aberto (um link `discord://` clicado no navegador), nada
   é re-armado: o processo novo só entrega o link ao existente e sai.
2. **Espera até 20 s a piscina ter proxy.** No login o serviço sobe antes de
   validar o primeiro; abrir o Discord nesse vão o faria nascer pelo IP
   brasileiro.
3. **Acrescenta o PAC no lugar certo** da linha de comando: logo depois do
   programa no `.deb` e no Snap, e logo depois do id do aplicativo no Flatpak
   (antes dele as opções são do `flatpak run`).

Se o serviço não responder, o Discord abre assim mesmo e você recebe um aviso.
Com o PAC inacessível o Chromium fala direto: o pior caso é abrir sem a
correção, nunca não abrir.

O serviço reconhece o Discord pelo `/proc`: o processo principal é o `Discord`
cujo pai não é outro `Discord`, identificado pelo PID **e** pela hora em que
nasceu — o Linux também reaproveita PIDs. Quando um Discord novo aparece, o
serviço lê a linha de comando dele. Se o PAC não está lá — aberto pelo terminal,
por outro atalho, por um autostart antigo —, ele avisa com uma notificação. Não
reinicia nada sozinho: fechar o Discord no meio do uso por palpite seria pior.

## O que fica no seu `$HOME`

| Caminho | O que é |
| --- | --- |
| `~/.local/bin/fol-discord` | o programa |
| `~/.config/systemd/user/fol-discord.service` | o serviço, que sobe no login |
| `~/.local/share/applications/<atalho do Discord>.desktop` | a cópia do atalho, com o `Exec` trocado |
| `~/.config/autostart/discord.desktop` | só se já existia: a mesma troca, para o Discord que abre com o sistema |
| `~/.local/share/fol-discord/` | log, marcador da piscina, manifesto e cópia dos originais |
| `$XDG_RUNTIME_DIR/fol-discord.sock` | o socket de controle, `0600`, enquanto o serviço roda |

As únicas portas são as mesmas do Windows, só em `127.0.0.1`: SOCKS `9250` e
PAC `9251`.

O nome do atalho é o que cada pacote usa: `discord_discord.desktop` no Snap,
`discord.desktop` no `.deb`, `com.discordapp.Discord.desktop` no Flatpak.

## Comandos

```bash
fol-discord status              # o estado atual
fol-discord reiniciar-discord   # fecha e reabre só o Discord, pela correção
fol-discord abrir-discord       # abre o Discord pela correção (o atalho usa este)
fol-discord pausar              # tudo do Discord sai direto, até retomar
fol-discord retomar             # religa a correção (vale na próxima abertura)
fol-discord desinstalar         # remove tudo
fol-discord rodar               # o serviço em primeiro plano, para depurar
```

O log sai no arquivo e no journald:

```bash
journalctl --user -u fol-discord -f
```

## Pausar

No Windows pausar tira o PAC do proxy do sistema. Aqui o PAC está na linha de
comando do Discord e não sai dela com ele aberto, então quem pausa é o
**serviço**: pausado, nada sai pelo exterior, nem na abertura, e quem estava
no exterior é derrubado e reconecta direto. A pausa é o arquivo
`~/.local/share/fol-discord/pausado`, e continua valendo depois de reiniciar o
serviço ou o computador. O botão da janela e o item da bandeja fazem o mesmo
que `fol-discord pausar` e `retomar`.

Retomar não muda a sessão que já está aberta: a região dela foi decidida
quando ela nasceu. Reinicie o Discord para a correção valer de novo.

## Desinstalar

```bash
fol-discord desinstalar
```

A instalação grava num manifesto tudo o que criou ou trocou, com cópia do
original de qualquer arquivo que já existia. Desinstalar segue esse manifesto:
apaga o que foi criado, devolve o que foi trocado, remove as pastas que criou se
ficaram vazias, e apaga a pasta de dados. Um atalho que você mudou depois da
instalação não é apagado.

Pela janela, **Desinstalar** faz o mesmo e tira também o autostart da
bandeja. O AppImage é um arquivo seu: apague quando quiser.

Se o Discord estiver aberto pela correção, ele é fechado: o PAC que ele leu
aponta para um proxy que acabou de sair do ar. Abra de novo pelo menu e ele já
sai pelo seu IP normal.

## Problemas

Comece pelo estado:

```bash
fol-discord status
```

### "Discord aberto sem o FOL"

O Discord foi aberto por um caminho que não passa pelo atalho: pelo terminal,
por um atalho antigo fixado no dock, ou pelo "abrir com o sistema". A correção
não vale nessa sessão. Feche o Discord e abra pelo menu, ou:

```bash
fol-discord reiniciar-discord
```

Se o aviso volta toda vez que você abre pelo menu, confira a linha `atalho` do
`status`: ela tem que dizer `sobreposto`. O dock do GNOME guarda o *nome* do
atalho, então um ícone fixado nele também passa pela cópia; um lançador criado
à mão em outro lugar, com o caminho do Discord escrito dentro, não passa.

### O Discord ficou sem conexão nenhuma

O serviço caiu com o Discord aberto. O PAC que o Discord leu manda o tráfego do
Discord para o proxy local, e sem ele não há conexão. O serviço volta sozinho
em segundos (`Restart=on-failure`); se não voltar:

```bash
systemctl --user status fol-discord
systemctl --user start fol-discord
```

### "serviço do FOL fora do ar" ao abrir

```bash
systemctl --user status fol-discord
journalctl --user -u fol-discord -n 50
```

### `fol-discord: command not found`

O `~/.local/bin` só entra no PATH quando a pasta já existe no login. Se ela foi
criada pela instalação, saia e entre de novo na sessão — ou use o caminho
completo, `~/.local/bin/fol-discord`.

### A instalação recusa o caminho

O `Exec` de um atalho tem regras próprias de aspas. A instalação só aceita um
`$HOME` sem espaços nem símbolos, em vez de arriscar um atalho que não abre.

### Atualizei o Discord e o menu voltou a abrir sem a correção

Uma atualização que muda o atalho do pacote não muda a cópia no seu `$HOME`, que
continua valendo. Se o pacote mudou o nome do atalho, reinstale:

```bash
fol-discord instalar
```

### A transmissão de tela continua quebrada

Veja por onde as conexões saíram:

```bash
journalctl --user -u fol-discord -n 60 -o cat
```

O esperado numa abertura é `o atalho avisou que o Discord vai abrir`, depois
`Discord novo no ar`, linhas `exterior discord.com:443` e
`exterior gateway.discord.gg:443`, e por fim `sessão aberta após N s`. O resto do
diagnóstico é o mesmo do Windows, em [Problemas](problemas.md).
