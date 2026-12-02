//! Localiza e reinicia o Discord.
//!
//! A correção só vale a partir da próxima abertura do Discord. Pedir isso ao
//! usuário é um passo que ele esquece — então o instalador faz sozinho.

use anyhow::Result;
#[cfg(windows)]
use std::{ffi::OsStr, path::PathBuf, process::Command, time::Duration};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use crate::{processos::Processo, sessao::Identidade};

#[cfg(target_os = "linux")]
pub use linux::{comando, com_flag_pac, tem_flag_pac};

/// O lançador do Discord é detalhe interno: a janela do FOL-discord nunca
/// deve revelar esse processo ao usuário.
#[cfg(windows)]
fn comando_oculto(programa: impl AsRef<OsStr>) -> Command {
    let mut comando = Command::new(programa);
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    comando.creation_flags(CREATE_NO_WINDOW);
    comando
}

/// O lançador do Squirrel, que sempre aponta para a versão instalada no
/// momento. Chamar por ele evita fixar `app-1.0.xxxx` no código e sobreviver
/// mal à próxima atualização do Discord.
#[cfg(windows)]
pub fn lancador() -> Option<PathBuf> {
    let base = std::env::var("LOCALAPPDATA").ok()?;
    let p = PathBuf::from(base).join("Discord").join("Update.exe");
    p.exists().then_some(p)
}

/// Os nomes de processo do Discord. No Windows a comparação ignora
/// maiúsculas, então um nome basta. No Linux o `comm` é o nome do executável:
/// `Discord` no `.deb`, no Flatpak (`/app/discord/Discord`) e no Snap
/// (`/snap/discord/<revisão>/usr/share/discord/Discord`); alguns pacotes de
/// distribuição usam `discord`.
#[cfg(windows)]
const IMAGENS: &[&str] = &["Discord.exe"];
#[cfg(not(windows))]
const IMAGENS: &[&str] = &["Discord", "discord"];

fn processos_discord() -> Vec<Processo> {
    IMAGENS
        .iter()
        .flat_map(|nome| crate::processos::processos_por_nome(nome))
        .collect()
}

pub fn esta_rodando() -> bool {
    !processos_discord().is_empty()
}

/// O processo principal do Discord no ar, com a hora em que nasceu.
///
/// O Discord roda vários `Discord.exe` — numa máquina comum são sete: o
/// principal e seis filhos, entre GPU, renderizadores e utilitários. Filho
/// nasce e morre no meio do uso; o principal, não. É a identidade dele que
/// denuncia um reinício, e é por isso que um Ctrl+R não conta como um.
///
/// O principal é o único cujo pai não é outro `Discord.exe`. A hora de
/// criação vai junto porque o Windows reaproveita PIDs depressa o bastante
/// para um Discord novo nascer com o número do antigo.
pub fn principal() -> Option<Identidade> {
    principal_entre(&processos_discord(), crate::processos::criado_em)
}

fn principal_entre(
    processos: &[Processo],
    criado_em: impl Fn(u32) -> Option<u64>,
) -> Option<Identidade> {
    let nascidos: Vec<(Processo, Option<u64>)> =
        processos.iter().map(|p| (*p, criado_em(p.pid))).collect();

    // Um pai de verdade nasceu antes do filho. O lançador morre logo depois
    // de criar o principal, e o PID dele pode ser reaproveitado por um filho
    // do próprio Discord — aí o principal pareceria ter pai Discord, ninguém
    // sobraria como raiz, e o vigia declararia o Discord fechado com ele
    // aberto. Sem hora de criação de um dos dois, vale só o PID.
    let e_pai_de_verdade = |pai: u32, filho_nasceu: Option<u64>| {
        nascidos.iter().any(|(q, q_nasceu)| {
            q.pid == pai
                && match (q_nasceu, filho_nasceu) {
                    (Some(pai_nasceu), Some(filho_nasceu)) => *pai_nasceu <= filho_nasceu,
                    _ => true,
                }
        })
    };

    // Entre candidatos, o mais antigo — e quem tem hora conhecida vence quem
    // não tem, para um processo que o Windows não deixa consultar nunca
    // passar na frente do Discord deste usuário.
    let mais_antigo = |(p, nasceu): &&(Processo, Option<u64>)| (nasceu.is_none(), nasceu.unwrap_or(0), p.pid);

    let raiz = nascidos
        .iter()
        .filter(|(p, nasceu)| !e_pai_de_verdade(p.pai, *nasceu))
        .min_by_key(mais_antigo)
        // Com Discord na lista sempre há um Discord: se a árvore ficou sem
        // raiz por um pai fantasma, o mais antigo de todos é o principal.
        .or_else(|| nascidos.iter().min_by_key(mais_antigo))?;

    Some(Identidade {
        pid: raiz.0.pid,
        criado_em: raiz.1.unwrap_or(0),
    })
}

/// Encerra todas as janelas do Discord e só volta quando elas saíram de fato.
/// A espera é por handle de processo, não por relógio: reabrir cedo demais faz
/// o Discord fixar de novo a região errada.
#[cfg(windows)]
fn encerrar() {
    crate::processos::encerrar_por_nome(IMAGENS[0]);
    // Folga curta para o Squirrel soltar os arquivos antes do relançamento.
    std::thread::sleep(Duration::from_millis(500));
}

/// No Linux só o principal recebe o sinal: o Electron derruba os filhos ao
/// sair, e mandar SIGTERM para um renderizador antes faria o principal
/// mostrar uma tela de erro em vez de fechar. Quem sobrar — principal morto
/// à força — vai na segunda passada.
#[cfg(not(windows))]
fn encerrar() {
    if let Some(principal) = principal() {
        crate::processos::encerrar_todos(&[principal.pid]);
    }
    let resto: Vec<u32> = processos_discord().iter().map(|p| p.pid).collect();
    if !resto.is_empty() {
        crate::processos::encerrar_todos(&resto);
    }
}

/// Fecha e reabre o Discord. Devolve `false` quando não há Discord instalado
/// — o que não é erro: o serviço fica de pé e corrige na primeira abertura.
#[cfg(windows)]
pub fn reiniciar() -> Result<bool> {
    let Some(lancador) = lancador() else {
        return Ok(false);
    };
    let estava_aberto = esta_rodando();
    if estava_aberto {
        encerrar();
    }
    comando_oculto(lancador)
        .args(["--processStart", "Discord.exe"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(true)
}

/// Fecha e reabre o Discord, pelo atalho do próprio FOL (`abrir-discord`):
/// é ele que avisa o serviço, espera a piscina e acrescenta o PAC. Reabrir
/// direto pelo binário do Discord abriria sem a correção.
#[cfg(target_os = "linux")]
pub fn reiniciar() -> Result<bool> {
    use std::os::unix::process::CommandExt;

    let Some(comando) = comando() else {
        return Ok(false);
    };
    if esta_rodando() {
        encerrar();
    }
    std::process::Command::new(std::env::current_exe()?)
        .arg("abrir-discord")
        .arg("--")
        .args(&comando)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        // Grupo próprio: o Discord não pode morrer junto com o terminal que
        // pediu o reinício.
        .process_group(0)
        .spawn()?;
    Ok(true)
}

/// Só encerra, sem reabrir. Usado na desinstalação: reabrir na hora faria o
/// Discord fixar de novo a região errada.
pub fn encerrar_se_aberto() -> bool {
    if esta_rodando() {
        encerrar();
        true
    } else {
        false
    }
}

/// Achar o Discord instalado e preparar a linha de comando dele no Linux.
#[cfg(target_os = "linux")]
mod linux {
    use std::path::Path;

    const FLAG_PAC: &str = "--proxy-pac-url=";
    const APP_FLATPAK: &str = "com.discordapp.Discord";

    /// O comando que abre o Discord instalado, na ordem em que os pacotes
    /// costumam conviver: o `.deb` oficial, depois Snap, depois Flatpak.
    pub fn comando() -> Option<Vec<String>> {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        comando_entre(|p| Path::new(p).exists(), home.as_deref())
    }

    pub(super) fn comando_entre(
        existe: impl Fn(&str) -> bool,
        home: Option<&Path>,
    ) -> Option<Vec<String>> {
        for binario in [
            "/usr/share/discord/Discord", // .deb oficial
            "/usr/bin/discord",
            "/opt/discord/Discord", // tar.gz e alguns pacotes de distribuição
            "/snap/bin/discord",
        ] {
            if existe(binario) {
                return Some(vec![binario.to_string()]);
            }
        }
        let flatpak_usuario = home.map(|h| {
            h.join(".local/share/flatpak/app")
                .join(APP_FLATPAK)
                .display()
                .to_string()
        });
        let flatpak_sistema = format!("/var/lib/flatpak/app/{APP_FLATPAK}");
        if existe(&flatpak_sistema) || flatpak_usuario.is_some_and(|p| existe(&p)) {
            return Some(vec!["flatpak".into(), "run".into(), APP_FLATPAK.into()]);
        }
        None
    }

    /// A linha de comando com o PAC acrescentado, no lugar em que o
    /// Chromium ainda o lê como opção.
    ///
    /// - Binário direto (`.deb`, Snap): logo depois do programa. O atalho do
    ///   Snap termina em `--url -- %u`, e depois do `--` tudo é argumento.
    /// - Flatpak: logo depois do id do aplicativo. Antes dele as opções são do
    ///   `flatpak run`, que recusaria uma opção desconhecida.
    ///
    /// Se o comando já traz um PAC, ele fica como está: quem pôs sabe o que
    /// quer, e dois PACs na mesma linha seriam uma aposta em qual vence.
    pub fn com_flag_pac(comando: &[String], url: &str) -> Vec<String> {
        let mut saida = comando.to_vec();
        if saida.is_empty() || saida.iter().any(|a| a.starts_with(FLAG_PAC)) {
            return saida;
        }
        let e_flatpak = Path::new(&saida[0]).file_name().is_some_and(|n| n == "flatpak");
        let posicao = if e_flatpak {
            saida
                .iter()
                .position(|a| a == "run")
                .and_then(|run| {
                    saida[run + 1..]
                        .iter()
                        .position(|a| !a.starts_with('-'))
                        .map(|i| run + 1 + i + 1)
                })
                .unwrap_or(saida.len())
        } else {
            1
        };
        saida.insert(posicao, format!("{FLAG_PAC}{url}"));
        saida
    }

    /// Se o processo foi aberto com o nosso PAC. `None` quando não dá para
    /// ler a linha de comando — processo já saiu, ou é de outro usuário —, e
    /// aí não há o que afirmar.
    pub fn tem_flag_pac(pid: u32, url: &str) -> Option<bool> {
        let bruto = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        Some(linha_tem_flag(&bruto, url))
    }

    /// O `cmdline` deveria trazer um argumento por `\0`, mas o Chromium
    /// reescreve o título do processo principal ao subir: todos os
    /// argumentos viram uma string só, separada por espaço, com um único
    /// `\0` no fim. Separar pelos dois cobre as duas formas — e a URL do PAC
    /// não tem espaço.
    pub(super) fn linha_tem_flag(cmdline: &[u8], url: &str) -> bool {
        let procurada = format!("{FLAG_PAC}{url}");
        cmdline
            .split(|b| *b == 0 || b.is_ascii_whitespace())
            .any(|arg| arg == procurada.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, pai: u32) -> Processo {
        Processo { pid, pai }
    }

    /// A árvore de uma máquina de verdade: o principal nasceu do lançador
    /// (que já saiu) e os seis filhos nasceram dele.
    fn arvore_comum() -> Vec<Processo> {
        vec![
            p(4000, 3990),
            p(4100, 4000),
            p(4200, 4000),
            p(4300, 4000),
            p(4400, 4000),
            p(4500, 4000),
            p(4600, 4000),
        ]
    }

    #[test]
    fn o_principal_e_quem_nao_tem_pai_discord() {
        let principal = principal_entre(&arvore_comum(), |pid| Some(u64::from(pid) * 10));
        assert_eq!(
            principal,
            Some(Identidade {
                pid: 4000,
                criado_em: 40_000
            })
        );
    }

    #[test]
    fn filho_novo_nao_muda_o_principal() {
        let mut arvore = arvore_comum();
        let antes = principal_entre(&arvore, |_| Some(1));

        // Um renderizador morreu e outro nasceu: Ctrl+R, troca de servidor.
        arvore.retain(|p| p.pid != 4300);
        arvore.push(p(4700, 4000));
        assert_eq!(principal_entre(&arvore, |_| Some(1)), antes);
    }

    #[test]
    fn sem_discord_nao_ha_principal() {
        assert_eq!(principal_entre(&[], |_| Some(1)), None);
    }

    #[test]
    fn sem_hora_de_criacao_o_pid_ainda_identifica() {
        // O Windows recusou a pergunta — processo de outro usuário, por
        // exemplo. Melhor um Discord identificado só pelo PID do que nenhum.
        let principal = principal_entre(&arvore_comum(), |_| None);
        assert_eq!(principal.map(|i| i.pid), Some(4000));
    }

    #[test]
    fn pid_do_lancador_reaproveitado_por_um_filho_nao_esconde_o_principal() {
        // O principal nasceu do lançador 3990, que morreu; um renderizador
        // nasceu depois com esse mesmo número. Pelo PID sozinho a árvore vira
        // um ciclo sem raiz — e o vigia declararia o Discord fechado com ele
        // aberto, deixando a janela em Abertura sem prazo nenhum.
        let arvore = vec![p(4000, 3990), p(3990, 4000), p(4200, 4000), p(4300, 4000)];
        let hora = |pid: u32| Some(if pid == 4000 { 100 } else { 105 + u64::from(pid) });
        assert_eq!(
            principal_entre(&arvore, hora),
            Some(Identidade {
                pid: 4000,
                criado_em: 100
            })
        );

        // Sem hora nenhuma o ciclo não tem como ser desfeito, mas a lista não
        // está vazia: ainda assim há um Discord, e a escolha é estável.
        let sem_hora = principal_entre(&arvore, |_| None);
        assert!(sem_hora.is_some(), "Discord de pé nunca vira None");
        assert_eq!(principal_entre(&arvore, |_| None), sem_hora);
    }

    #[test]
    fn raiz_sem_hora_nao_passa_na_frente_da_raiz_com_hora() {
        // Duas raízes: a deste usuário, com hora, e uma que o Windows não
        // deixa consultar. A desconhecida não pode virar a identidade.
        let arvore = vec![p(4000, 1), p(9000, 2)];
        let hora = |pid: u32| (pid == 4000).then_some(500);
        assert_eq!(principal_entre(&arvore, hora).map(|i| i.pid), Some(4000));
    }

    #[test]
    fn com_o_principal_morto_os_filhos_ainda_dao_uma_identidade_estavel() {
        // O principal caiu e os filhos ainda não: todos viram raiz. A escolha
        // é a mais antiga, e continua a mesma enquanto eles não morrerem.
        let orfaos = vec![p(4100, 4000), p(4200, 4000), p(4300, 4000)];
        let hora = |pid: u32| Some(u64::from(pid));
        assert_eq!(principal_entre(&orfaos, hora).map(|i| i.pid), Some(4100));
        assert_eq!(principal_entre(&orfaos, hora).map(|i| i.pid), Some(4100));
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::super::linux::*;
        use super::*;
        use std::path::Path;

        const PAC: &str = "http://127.0.0.1:9251/proxy.pac";

        fn v(args: &[&str]) -> Vec<String> {
            args.iter().map(|s| s.to_string()).collect()
        }

        /// A árvore de um Discord Snap de verdade: o principal é filho do
        /// `systemd --user` (2963), os zygotes são filhos dele e os
        /// renderizadores são filhos do zygote — não do principal.
        #[test]
        fn no_linux_o_principal_e_o_de_pai_nao_discord() {
            let arvore = vec![
                p(8468, 2963),
                p(8780, 8468),
                p(8781, 8468),
                p(8900, 8781),
                p(8901, 8781),
            ];
            let hora = |pid: u32| Some(u64::from(pid));
            assert_eq!(principal_entre(&arvore, hora).map(|i| i.pid), Some(8468));
        }

        #[test]
        fn pac_entra_antes_do_separador_do_snap() {
            assert_eq!(
                com_flag_pac(&v(&["/snap/bin/discord", "--url", "--", "discord://x"]), PAC),
                v(&[
                    "/snap/bin/discord",
                    "--proxy-pac-url=http://127.0.0.1:9251/proxy.pac",
                    "--url",
                    "--",
                    "discord://x"
                ])
            );
        }

        #[test]
        fn pac_entra_depois_do_id_no_flatpak() {
            // O Exec que o Flatpak exporta, com as opções do `flatpak run`
            // antes do id e o encaminhamento de arquivo depois.
            let exec = v(&[
                "/usr/bin/flatpak",
                "run",
                "--branch=stable",
                "--arch=x86_64",
                "--command=com.discordapp.Discord",
                "--file-forwarding",
                "com.discordapp.Discord",
                "@@u",
                "%u",
                "@@",
            ]);
            let saida = com_flag_pac(&exec, PAC);
            assert_eq!(saida[6], "com.discordapp.Discord");
            assert_eq!(saida[7], "--proxy-pac-url=http://127.0.0.1:9251/proxy.pac");
            assert_eq!(&saida[8..], &exec[7..]);
        }

        #[test]
        fn pac_ja_presente_nao_duplica() {
            let com = v(&["/usr/share/discord/Discord", "--proxy-pac-url=http://outro/pac"]);
            assert_eq!(com_flag_pac(&com, PAC), com);
            assert_eq!(com_flag_pac(&[], PAC), Vec::<String>::new());
        }

        #[test]
        fn le_a_flag_na_linha_de_comando() {
            let com = b"/snap/discord/320/usr/share/discord/Discord\0--use-tray-icon\0\
                --proxy-pac-url=http://127.0.0.1:9251/proxy.pac\0--url\0--\0";
            assert!(linha_tem_flag(com, PAC));
            let sem = b"/snap/discord/320/usr/share/discord/Discord\0--use-tray-icon\0";
            assert!(!linha_tem_flag(sem, PAC));
            // O título reescrito pelo Chromium, como o `/proc` mostra de um
            // Discord Snap de verdade: tudo numa string, um `\0` só no fim.
            let reescrito = b"/snap/discord/320/usr/share/discord/Discord --use-tray-icon \
                --no-sandbox --ozone-platform=x11 \
                --proxy-pac-url=http://127.0.0.1:9251/proxy.pac\0";
            assert!(linha_tem_flag(reescrito, PAC));
            assert!(!linha_tem_flag(
                b"/snap/discord/320/usr/share/discord/Discord --use-tray-icon\0",
                PAC
            ));
            // PAC de outra porta não é o nosso.
            let outro = b"Discord\0--proxy-pac-url=http://127.0.0.1:1/proxy.pac\0";
            assert!(!linha_tem_flag(outro, PAC));
        }

        #[test]
        fn acha_o_discord_de_cada_pacote() {
            let so = |alvo: &'static str| move |p: &str| p == alvo;
            let home = Some(Path::new("/home/u"));
            assert_eq!(
                comando_entre(so("/usr/share/discord/Discord"), home),
                Some(v(&["/usr/share/discord/Discord"]))
            );
            assert_eq!(
                comando_entre(so("/snap/bin/discord"), home),
                Some(v(&["/snap/bin/discord"]))
            );
            let flatpak = Some(v(&["flatpak", "run", "com.discordapp.Discord"]));
            assert_eq!(
                comando_entre(so("/var/lib/flatpak/app/com.discordapp.Discord"), home),
                flatpak
            );
            assert_eq!(
                comando_entre(
                    so("/home/u/.local/share/flatpak/app/com.discordapp.Discord"),
                    home
                ),
                flatpak
            );
            assert_eq!(comando_entre(|_| false, home), None);
        }
    }
}
