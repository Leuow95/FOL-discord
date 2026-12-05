//! O equivalente Linux de `windows.rs`: instalar, desinstalar e status.
//!
//! O desenho é outro: no Linux não há proxy automático global para ligar. O
//! PAC é entregue só ao Discord, pela linha de comando do Chromium
//! (`--proxy-pac-url`), através de um `.desktop` sobreposto no `$HOME`. Nada
//! no sistema muda, e nada pede root.
//!
//! O que a instalação deixa no `$HOME`:
//!
//! - o binário em `~/.local/bin/fol-discord`;
//! - um serviço do systemd do usuário, que sobe no login;
//! - uma cópia do atalho do Discord em `~/.local/share/applications`, com o
//!   `Exec` passando pelo `fol-discord abrir-discord` — mesma identidade do
//!   original, então o menu mostra só ela;
//! - a mesma troca no `~/.config/autostart/discord.desktop`, se ele existir.
//!
//! Tudo isso vai para um manifesto na pasta de dados, com cópia do original de
//! qualquer arquivo que já existia. Desinstalar segue o manifesto, e não uma
//! lista fixa: remove só o que foi criado e devolve o que foi trocado.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use crate::discord;

/// Linha que marca um `.desktop` como escrito por nós. É uma chave `X-`,
/// que a especificação reserva para extensões e todo lançador ignora.
const MARCA: &str = "X-FOL-Discord=true";
const UNIDADE: &str = "fol-discord.service";

/// Os atalhos do Discord, pelo nome que cada pacote usa: Snap, `.deb` e
/// Flatpak. O nome importa — o `.desktop` no `$HOME` só substitui o do
/// sistema se tiver exatamente o mesmo.
const ATALHOS: &[&str] = &[
    "discord_discord.desktop",
    "discord.desktop",
    "com.discordapp.Discord.desktop",
];

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| ".".into())
}

/// Uma pasta base do XDG. A especificação manda ignorar caminho relativo e
/// usar o padrão em `$HOME`.
fn base_xdg(variavel: &str, padrao: &str) -> PathBuf {
    base_xdg_de(std::env::var_os(variavel).map(PathBuf::from), &home(), padrao)
}

fn base_xdg_de(valor: Option<PathBuf>, home: &Path, padrao: &str) -> PathBuf {
    valor
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(padrao))
}

/// `$XDG_DATA_HOME/fol-discord`, padrão `~/.local/share/fol-discord`.
pub fn pasta_dados() -> PathBuf {
    base_xdg("XDG_DATA_HOME", ".local/share").join("fol-discord")
}

/// Onde o binário fica depois de instalado: `~/.local/bin`, que as
/// distribuições comuns já põem no PATH da sessão. Fixo, e não XDG: é o
/// mesmo caminho que a unidade do systemd chama por `%h`.
pub fn caminho_instalado() -> PathBuf {
    home().join(".local/bin/fol-discord")
}

fn caminho_unidade() -> PathBuf {
    base_xdg("XDG_CONFIG_HOME", ".config")
        .join("systemd/user")
        .join(UNIDADE)
}

fn pasta_atalhos_usuario() -> PathBuf {
    base_xdg("XDG_DATA_HOME", ".local/share").join("applications")
}

fn caminho_autostart() -> PathBuf {
    base_xdg("XDG_CONFIG_HOME", ".config").join("autostart/discord.desktop")
}

/// Onde os pacotes deixam o atalho original, na ordem em que vale procurar.
fn pastas_atalhos_sistema() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/var/lib/snapd/desktop/applications"),
        pasta_dados()
            .parent()
            .map(|p| p.join("flatpak/exports/share/applications"))
            .unwrap_or_default(),
        PathBuf::from("/var/lib/flatpak/exports/share/applications"),
        PathBuf::from("/usr/local/share/applications"),
        PathBuf::from("/usr/share/applications"),
    ]
}

const UNIDADE_TEXTO: &str = "\
[Unit]
Description=FOL-discord: o Discord abre por um IP estrangeiro e depois fala direto
Documentation=https://github.com/schacal/FOL-discord

[Service]
ExecStart=%h/.local/bin/fol-discord rodar
Restart=on-failure
RestartSec=3

[Install]
WantedBy=default.target
";

// ---------------------------------------------------------------------------
// Manifesto
// ---------------------------------------------------------------------------

/// O que a instalação tocou, para a desinstalação desfazer com precisão.
#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
struct Manifesto {
    /// Arquivos escritos. `original` aponta para a cópia guardada quando o
    /// arquivo já existia antes; `None` quer dizer que fomos nós que criamos.
    arquivos: Vec<Arquivo>,
    /// Pastas que não existiam e foram criadas, na ordem de criação.
    pastas: Vec<PathBuf>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Arquivo {
    caminho: PathBuf,
    original: Option<PathBuf>,
}

fn caminho_manifesto() -> PathBuf {
    pasta_dados().join("manifesto.json")
}

impl Manifesto {
    fn ler() -> Result<Option<Self>> {
        match std::fs::read(caminho_manifesto()) {
            Ok(bytes) => Ok(Some(
                serde_json::from_slice(&bytes).context("lendo o manifesto")?,
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).context("lendo o manifesto"),
        }
    }

    /// Grava a cada passo, e não só no fim: uma instalação que falha no meio
    /// ainda precisa ser desfeita pelo que chegou a fazer.
    fn gravar(&self) -> Result<()> {
        let texto = serde_json::to_vec_pretty(self)?;
        escrever_trocando(&caminho_manifesto(), &texto, false)
    }

    /// Cria a pasta e as que faltarem acima dela, anotando cada uma.
    fn criar_pasta(&mut self, pasta: &Path) -> Result<()> {
        let mut faltando = Vec::new();
        let mut atual = Some(pasta);
        while let Some(p) = atual {
            if p.exists() {
                break;
            }
            faltando.push(p.to_path_buf());
            atual = p.parent();
        }
        for p in faltando.into_iter().rev() {
            std::fs::create_dir(&p).with_context(|| format!("criando {}", p.display()))?;
            self.pastas.push(p);
        }
        self.gravar()
    }

    /// Escreve um arquivo que a desinstalação vai desfazer. Se ele já existia
    /// e ainda não estava no manifesto, o original é guardado antes. Numa
    /// reinstalação o arquivo já está no manifesto e a cópia guardada é a de
    /// antes da primeira instalação — guardar de novo guardaria a nossa.
    fn escrever(&mut self, caminho: &Path, conteudo: &[u8], executavel: bool) -> Result<()> {
        if let Some(pasta) = caminho.parent() {
            self.criar_pasta(pasta)?;
        }
        if !self.arquivos.iter().any(|a| a.caminho == caminho) {
            let original = if caminho.exists() {
                let copia = pasta_dados()
                    .join("originais")
                    .join(format!("{}-{}", self.arquivos.len(), nome(caminho)));
                std::fs::create_dir_all(copia.parent().unwrap_or(&copia))?;
                std::fs::copy(caminho, &copia)
                    .with_context(|| format!("guardando o original de {}", caminho.display()))?;
                Some(copia)
            } else {
                None
            };
            self.arquivos.push(Arquivo {
                caminho: caminho.to_path_buf(),
                original,
            });
            self.gravar()?;
        }
        escrever_trocando(caminho, conteudo, executavel)
    }
}

fn nome(caminho: &Path) -> String {
    caminho
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Escreve num arquivo ao lado e troca pelo nome. A troca é atômica, e é o
/// único jeito de substituir o binário enquanto o serviço roda a partir dele
/// (escrever por cima daria "text file busy").
fn escrever_trocando(caminho: &Path, conteudo: &[u8], executavel: bool) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let temporario = caminho.with_file_name(format!(".{}.novo", nome(caminho)));
    std::fs::write(&temporario, conteudo)
        .with_context(|| format!("escrevendo {}", temporario.display()))?;
    let modo = if executavel { 0o755 } else { 0o644 };
    std::fs::set_permissions(&temporario, std::fs::Permissions::from_mode(modo))?;
    std::fs::rename(&temporario, caminho)
        .with_context(|| format!("trocando {}", caminho.display()))
}

// ---------------------------------------------------------------------------
// Atalhos
// ---------------------------------------------------------------------------

/// O atalho do Discord com o `Exec` passando pelo `fol-discord`.
///
/// O comando original vai inteiro depois do `--`, com os códigos de campo
/// (`%u`) e tudo: quem os expande é o lançador, e o `abrir-discord` só
/// acrescenta o PAC. `DBusActivatable` sai porque, com ele, o lançador
/// ativa o aplicativo pelo D-Bus e nem olha o `Exec`. Ícone, nome e
/// associações de link ficam como estavam.
fn sobrepor_atalho(original: &str, binario: &str) -> String {
    let mut saida = Vec::new();
    for linha in original.lines() {
        let limpa = linha.trim();
        if let Some(comando) = limpa.strip_prefix("Exec=") {
            saida.push(format!("Exec={binario} abrir-discord -- {}", comando.trim()));
            continue;
        }
        if limpa.starts_with("DBusActivatable=") || limpa == MARCA {
            continue;
        }
        saida.push(linha.to_string());
        if limpa == "[Desktop Entry]" {
            saida.push(MARCA.to_string());
        }
    }
    saida.join("\n") + "\n"
}

/// O `Exec` de um `.desktop` tem regras de aspas próprias. Em vez de
/// implementá-las pela metade, só aceita caminho sem caractere especial —
/// o que cobre qualquer `$HOME` comum — e recusa o resto com uma mensagem.
fn caminho_para_exec(caminho: &Path) -> Result<String> {
    let texto = caminho.to_string_lossy();
    let aceito = |c: char| c.is_ascii_alphanumeric() || "/._-+@,:".contains(c);
    if !texto.chars().all(aceito) {
        bail!(
            "o caminho {texto} tem caracteres que o atalho não aceita sem aspas; \
             instale com um HOME sem espaços ou símbolos"
        );
    }
    Ok(texto.into_owned())
}

/// Os atalhos do Discord que existem no sistema, por nome.
fn atalhos_do_sistema() -> Vec<PathBuf> {
    let pastas = pastas_atalhos_sistema();
    ATALHOS
        .iter()
        .filter_map(|nome| {
            pastas
                .iter()
                .map(|p| p.join(nome))
                .find(|p| p.is_file())
        })
        .collect()
}

fn e_nosso(caminho: &Path) -> bool {
    std::fs::read_to_string(caminho).is_ok_and(|t| t.lines().any(|l| l.trim() == MARCA))
}

// ---------------------------------------------------------------------------
// systemd
// ---------------------------------------------------------------------------

fn systemctl(args: &[&str]) -> Result<String> {
    let saida = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("chamando o systemctl")?;
    let texto = String::from_utf8_lossy(&saida.stdout).trim().to_string();
    if !saida.status.success() {
        let erro = String::from_utf8_lossy(&saida.stderr).trim().to_string();
        bail!("systemctl --user {}: {}", args.join(" "), if erro.is_empty() { &texto } else { &erro });
    }
    Ok(texto)
}

/// Estado de uma pergunta ao systemd (`is-active`, `is-enabled`), que
/// responde com código de saída diferente de zero quando a resposta é "não".
fn systemctl_estado(pergunta: &str) -> String {
    Command::new("systemctl")
        .args(["--user", pergunta, UNIDADE])
        .stdin(Stdio::null())
        .output()
        .map(|s| String::from_utf8_lossy(&s.stdout).trim().to_string())
        .unwrap_or_else(|_| "desconhecido".into())
}

// ---------------------------------------------------------------------------
// Comandos
// ---------------------------------------------------------------------------

pub fn instalar(reiniciar_discord: bool) -> Result<()> {
    let binario = caminho_instalado();
    let exec = caminho_para_exec(&binario)?;

    let mut manifesto = Manifesto::ler()?.unwrap_or_default();
    std::fs::create_dir_all(pasta_dados()).context("criando a pasta de dados")?;
    manifesto.gravar()?;

    // O binário. Rodando a partir da cópia instalada não há o que copiar.
    let atual = std::env::current_exe().context("localizando o próprio executável")?;
    if atual != binario {
        let bytes = std::fs::read(&atual).context("lendo o próprio executável")?;
        manifesto.escrever(&binario, &bytes, true)?;
    }

    // Os atalhos. A fonte é sempre o do pacote, nunca a nossa cópia: numa
    // reinstalação o atalho do sistema pode ter mudado (atualização do Snap).
    let mut atalhos = Vec::new();
    for fonte in atalhos_do_sistema() {
        let texto = std::fs::read_to_string(&fonte)
            .with_context(|| format!("lendo {}", fonte.display()))?;
        let destino = pasta_atalhos_usuario().join(nome(&fonte));
        manifesto.escrever(&destino, sobrepor_atalho(&texto, &exec).as_bytes(), false)?;
        atalhos.push(destino);
    }

    // O "abrir com o sistema" do próprio Discord. Só se ele já existe: criar
    // um faria o Discord abrir sozinho no login sem você ter pedido.
    let autostart = caminho_autostart();
    if autostart.is_file() {
        let fonte = match manifesto.arquivos.iter().find(|a| a.caminho == autostart) {
            // Reinstalação: a base é o original guardado, não a nossa versão.
            Some(Arquivo { original: Some(o), .. }) => o.clone(),
            _ => autostart.clone(),
        };
        let texto = std::fs::read_to_string(&fonte)?;
        manifesto.escrever(&autostart, sobrepor_atalho(&texto, &exec).as_bytes(), false)?;
        atalhos.push(autostart);
    }

    // O marcador e a hora da checagem são de quem está subindo agora — a
    // mesma regra do Windows.
    let _ = std::fs::remove_file(crate::caminho_marcador());
    let _ = std::fs::remove_file(crate::caminho_ultima_validacao());

    manifesto.escrever(&caminho_unidade(), UNIDADE_TEXTO.as_bytes(), false)?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", UNIDADE])?;
    // `restart`, e não `start`: numa reinstalação o serviço antigo ainda
    // roda o binário anterior.
    systemctl(&["restart", UNIDADE])?;

    print!("Validando proxies");
    let mut pronta = false;
    for _ in 0..20 {
        std::thread::sleep(Duration::from_secs(3));
        print!(".");
        let _ = std::io::Write::flush(&mut std::io::stdout());
        if crate::porta_ocupada(crate::PORTA_SOCKS) && crate::piscina_pronta() {
            pronta = true;
            break;
        }
    }
    println!();
    if !pronta {
        println!("\nNenhum proxy respondeu a tempo. O serviço continua tentando —");
        println!("confira depois com `fol-discord status`.");
    }

    println!("\nInstalado.\n");
    println!("  executável : {}", binario.display());
    println!("  serviço    : {} (sobe no login)", caminho_unidade().display());
    for atalho in &atalhos {
        println!("  atalho     : {}", atalho.display());
    }
    if atalhos.is_empty() {
        println!("  atalho     : nenhum atalho do Discord encontrado; abra com");
        println!("               `fol-discord abrir-discord`");
    }
    println!("  log        : {}", crate::caminho_log().display());
    println!("               journalctl --user -u fol-discord");

    if reiniciar_discord && pronta {
        match discord::reiniciar() {
            Ok(true) => println!("\nDiscord reiniciado pelo atalho. Já está valendo."),
            Ok(false) => println!("\nDiscord não encontrado."),
            Err(e) => println!("\nNão consegui reiniciar o Discord ({e:#}). Feche e abra pelo menu."),
        }
    } else {
        println!("\nFeche o Discord e abra de novo pelo menu.");
    }
    Ok(())
}

pub fn desinstalar() -> Result<()> {
    let Some(manifesto) = Manifesto::ler()? else {
        bail!(
            "não há manifesto em {}: nada foi instalado por este programa, ou ele já foi removido",
            caminho_manifesto().display()
        );
    };

    let _ = systemctl(&["disable", "--now", UNIDADE]);

    // Um Discord aberto pelo atalho continua lendo o PAC antigo, que manda o
    // tráfego dele para um SOCKS que acabou de sair do ar. Melhor fechar e
    // deixar a reabertura com você do que deixá-lo sem conexão.
    let com_pac = discord::principal()
        .and_then(|p| discord::tem_flag_pac(p.pid, &crate::url_pac()))
        .unwrap_or(false);
    let fechou = com_pac && discord::encerrar_se_aberto();

    let mut avisos = Vec::new();
    for arquivo in manifesto.arquivos.iter().rev() {
        match &arquivo.original {
            Some(original) => {
                if let Err(e) = std::fs::copy(original, &arquivo.caminho) {
                    avisos.push(format!("não consegui devolver {}: {e}", arquivo.caminho.display()));
                }
            }
            None => {
                // Um atalho que já não tem a nossa marca foi trocado por outra
                // coisa depois da instalação. Não é mais nosso para apagar.
                let atalho = arquivo.caminho.extension().is_some_and(|e| e == "desktop");
                if atalho && !e_nosso(&arquivo.caminho) {
                    avisos.push(format!("{} mudou depois da instalação; ficou", arquivo.caminho.display()));
                    continue;
                }
                match std::fs::remove_file(&arquivo.caminho) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => avisos.push(format!("não consegui apagar {}: {e}", arquivo.caminho.display())),
                }
            }
        }
    }
    let _ = systemctl(&["daemon-reload"]);
    let _ = std::fs::remove_file(crate::controle::caminho_socket());
    let _ = std::fs::remove_dir_all(pasta_dados());

    // Pastas criadas na instalação, da mais funda para a mais rasa. Só sai a
    // que ficou vazia: se você guardou algo nela depois, ela fica.
    for pasta in manifesto.pastas.iter().rev() {
        let _ = std::fs::remove_dir(pasta);
    }

    println!("Removido. O atalho do Discord voltou a ser o do pacote.");
    for aviso in &avisos {
        println!("  aviso: {aviso}");
    }
    if fechou {
        println!("O Discord foi fechado. Abra de novo e ele já sai pelo seu IP normal.");
    }
    Ok(())
}

pub fn status() -> Result<()> {
    let sim_nao = |b: bool| if b { "sim" } else { "não" };
    let manifesto = Manifesto::ler().ok().flatten().unwrap_or_default();

    println!("\nfol-discord {} (Linux)\n", env!("CARGO_PKG_VERSION"));
    println!("  instalado  : {}", sim_nao(caminho_instalado().exists()));
    println!(
        "  serviço    : {} (no login: {})",
        systemctl_estado("is-active"),
        systemctl_estado("is-enabled")
    );
    println!(
        "  portas     : SOCKS {} {}, PAC {} {}",
        crate::PORTA_SOCKS,
        if crate::porta_ocupada(crate::PORTA_SOCKS) { "escutando" } else { "fechada" },
        crate::PORTA_PAC,
        if crate::porta_ocupada(crate::PORTA_PAC) { "escutando" } else { "fechada" },
    );
    println!("  proxies    : {}", sim_nao(crate::piscina_pronta()));
    println!(
        "  correção   : {}",
        if crate::caminho_pausado().exists() { "PAUSADA (fol-discord retomar)" } else { "ligada" }
    );

    let atalhos: Vec<&Path> = manifesto
        .arquivos
        .iter()
        .map(|a| a.caminho.as_path())
        .filter(|c| c.extension().is_some_and(|e| e == "desktop"))
        .collect();
    if atalhos.is_empty() {
        println!("  atalhos    : nenhum sobreposto");
    }
    for atalho in atalhos {
        let estado = if e_nosso(atalho) { "sobreposto" } else { "MUDOU depois da instalação" };
        println!("  atalho     : {} ({estado})", atalho.display());
    }

    let discord_estado = match discord::principal() {
        None => "fechado".to_string(),
        Some(p) => match discord::tem_flag_pac(p.pid, &crate::url_pac()) {
            Some(true) => format!("aberto com a correção (pid {})", p.pid),
            Some(false) => format!("aberto SEM a correção (pid {}); reabra pelo atalho", p.pid),
            None => format!("aberto (pid {}); não deu para ler a linha de comando", p.pid),
        },
    };
    println!("  Discord    : {discord_estado}");
    println!("  log        : {}", crate::caminho_log().display());
    println!("               journalctl --user -u fol-discord");
    Ok(())
}

/// Um aviso na área de notificações. Falhar aqui não é erro: sem
/// `notify-send` — ou sem sessão gráfica — o aviso continua no log.
pub fn notificar(titulo: &str, corpo: &str) {
    let filho = Command::new("notify-send")
        .args(["--app-name=FOL-discord", "--icon=discord", titulo, corpo])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    // O serviço vive por dias: um filho que ninguém espera fica zumbi até
    // ele sair. Esperar num fio à parte não segura quem avisou.
    if let Ok(mut filho) = filho {
        std::thread::spawn(move || {
            let _ = filho.wait();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasta_xdg_segue_a_variavel() {
        assert_eq!(
            base_xdg_de(Some("/x/dados".into()), Path::new("/home/u"), ".local/share"),
            PathBuf::from("/x/dados")
        );
    }

    #[test]
    fn sem_xdg_usa_o_padrao_da_especificacao() {
        assert_eq!(
            base_xdg_de(None, Path::new("/home/u"), ".local/share"),
            PathBuf::from("/home/u/.local/share")
        );
    }

    #[test]
    fn xdg_relativo_e_ignorado() {
        assert_eq!(
            base_xdg_de(Some("relativo".into()), Path::new("/home/u"), ".config"),
            PathBuf::from("/home/u/.config")
        );
    }

    /// O atalho que o Snap do Discord instala, como está nesta máquina.
    const SNAP: &str = "[Desktop Entry]
X-SnapInstanceName=discord
Name=Discord
StartupWMClass=discord
X-SnapAppName=discord
Exec=/snap/bin/discord --url -- %u
Icon=/snap/discord/current/meta/gui/icon.png
Type=Application
Categories=Network;InstantMessaging;
MimeType=x-scheme-handler/discord;
";

    #[test]
    fn atalho_troca_so_o_exec_e_ganha_a_marca() {
        let novo = sobrepor_atalho(SNAP, "/home/u/.local/bin/fol-discord");
        assert!(novo.contains(
            "\nExec=/home/u/.local/bin/fol-discord abrir-discord -- /snap/bin/discord --url -- %u\n"
        ));
        assert!(novo.starts_with("[Desktop Entry]\nX-FOL-Discord=true\n"));
        // Todo o resto continua igual, linha por linha.
        let sem_exec = |t: &str| {
            t.lines()
                .filter(|l| !l.starts_with("Exec=") && *l != MARCA)
                .map(String::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(sem_exec(&novo), sem_exec(SNAP));
    }

    #[test]
    fn sobrepor_duas_vezes_nao_acumula() {
        let uma = sobrepor_atalho(SNAP, "/b/fol-discord");
        // Reaplicar sobre a nossa própria versão (autostart reinstalado sem
        // original guardado) não pode duplicar a marca.
        let duas = sobrepor_atalho(&uma, "/b/fol-discord");
        assert_eq!(duas.matches(MARCA).count(), 1);
    }

    #[test]
    fn ativacao_por_dbus_sai_para_o_exec_valer() {
        let flatpak = "[Desktop Entry]\nName=Discord\nDBusActivatable=true\n\
                       Exec=/usr/bin/flatpak run com.discordapp.Discord @@u %U @@\n";
        let novo = sobrepor_atalho(flatpak, "/b/fol-discord");
        assert!(!novo.contains("DBusActivatable"));
        assert!(novo.contains(
            "Exec=/b/fol-discord abrir-discord -- /usr/bin/flatpak run com.discordapp.Discord @@u %U @@"
        ));
    }

    #[test]
    fn caminho_com_espaco_e_recusado_no_exec() {
        assert!(caminho_para_exec(Path::new("/home/fulano-de-tal/.local/bin/fol-discord")).is_ok());
        assert!(caminho_para_exec(Path::new("/home/meu nome/.local/bin/fol-discord")).is_err());
        assert!(caminho_para_exec(Path::new("/home/u$x/.local/bin/fol-discord")).is_err());
    }

    #[test]
    fn manifesto_ida_e_volta() {
        let m = Manifesto {
            arquivos: vec![
                Arquivo { caminho: "/h/.local/bin/fol-discord".into(), original: None },
                Arquivo {
                    caminho: "/h/.config/autostart/discord.desktop".into(),
                    original: Some("/h/.local/share/fol-discord/originais/1-discord.desktop".into()),
                },
            ],
            pastas: vec!["/h/.local/bin".into()],
        };
        let texto = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<Manifesto>(&texto).unwrap(), m);
    }
}
