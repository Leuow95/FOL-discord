//! O socket de controle do serviço no Linux: por onde o atalho
//! (`abrir-discord`) avisa que o Discord vai abrir.
//!
//! O aviso existe por causa de uma corrida que o vigia sozinho não ganha: o
//! Discord fala com o `discord.com` antes de o vigia notar que ele nasceu.
//! Com o Discord fechado há mais de um segundo a janela já está armada, mas
//! num fecha-e-abre rápido — o `reiniciar-discord` — ela ainda não está.
//!
//! É um socket unix em `$XDG_RUNTIME_DIR`, uma pasta que só o usuário lê, e o
//! arquivo é `0600`. Nada escuta em porta TCP para isto.
//!
//! O protocolo é uma linha de ida e uma de volta:
//!
//! ```text
//! -> abrindo
//! <- pronto <n>        a janela está armada e a piscina tem n proxies
//! <- discord-aberto    já havia um Discord; nada foi re-armado
//!
//! -> pausar | retomar  a janela gráfica ou `fol-discord pausar`
//! <- ok
//! ```
//!
//! A pausa vive no serviço, e não no PAC como no Windows: o PAC está na linha
//! de comando do Discord e não sai dela com ele aberto. Quem pede grava antes
//! o arquivo `pausado`, que é o que vale quando o serviço sobe de novo.

use anyhow::{bail, Context, Result};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use crate::{pool::Pool, sessao::Sessao, socks};

/// Quanto o atalho espera a piscina ter proxy. No logon o serviço sobe antes
/// de validar o primeiro; abrir o Discord nesse vão o faria nascer pelo IP
/// brasileiro. Mais do que isso e o clique no ícone parece não ter feito nada.
pub const ESPERA_PISCINA: Duration = Duration::from_secs(20);

/// Folga além da espera da piscina antes de o atalho desistir da resposta.
const FOLGA: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq, Eq)]
pub enum Resposta {
    Pronto(usize),
    DiscordAberto,
}

pub fn caminho_socket() -> PathBuf {
    // A especificação manda ignorar caminho relativo. Sem a variável — uma
    // sessão sem systemd-logind —, a pasta de dados é privada o bastante.
    match std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        Some(pasta) => pasta.join("fol-discord.sock"),
        None => crate::pasta_dados().join("fol-discord.sock"),
    }
}

/// Escuta o socket até o serviço cair.
pub async fn servir(sessao: Arc<Sessao>, piscina: Pool) -> Result<()> {
    let caminho = caminho_socket();

    // Um socket que sobrou de um serviço morto impede o bind. Só é apagado se
    // ninguém responde nele — senão seria arrancar o socket de outra cópia
    // viva do serviço.
    if std::os::unix::net::UnixStream::connect(&caminho).is_ok() {
        bail!("já há um serviço escutando em {}", caminho.display());
    }
    let _ = std::fs::remove_file(&caminho);
    if let Some(pasta) = caminho.parent() {
        std::fs::create_dir_all(pasta).context("criando a pasta do socket")?;
    }

    let ouvinte = tokio::net::UnixListener::bind(&caminho)
        .with_context(|| format!("abrindo {}", caminho.display()))?;
    std::fs::set_permissions(&caminho, std::fs::Permissions::from_mode(0o600))
        .context("restringindo o socket ao usuário")?;
    socks::log::linha(&format!("controle escutando em {}", caminho.display()));

    loop {
        let (conexao, _) = ouvinte.accept().await?;
        tokio::spawn(atender(conexao, sessao.clone(), piscina.clone()));
    }
}

async fn atender(conexao: tokio::net::UnixStream, sessao: Arc<Sessao>, piscina: Pool) {
    let (leitura, mut escrita) = conexao.into_split();
    let mut linha = String::new();
    let lido = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::io::BufReader::new(leitura).read_line(&mut linha),
    )
    .await;
    if !matches!(lido, Ok(Ok(n)) if n > 0) {
        return;
    }

    let resposta = match linha.trim() {
        "abrindo" => abrindo(&sessao, &piscina).await,
        "pausar" => {
            if sessao.definir_pausa(true) {
                socks::log::linha("correção pausada; o Discord passa a falar direto");
            }
            "ok\n".into()
        }
        "retomar" => {
            if sessao.definir_pausa(false) {
                socks::log::linha("correção retomada; vale na próxima abertura do Discord");
            }
            "ok\n".into()
        }
        outro => format!("erro comando desconhecido: {outro}\n"),
    };
    let _ = escrita.write_all(resposta.as_bytes()).await;
}

async fn abrindo(sessao: &Sessao, piscina: &Pool) -> String {
    // Com um Discord já no ar, o processo que o atalho vai abrir só entrega
    // um link `discord://` ao existente e sai. Re-armar agora jogaria a
    // sessão em curso de volta no exterior.
    let ja_aberto = tokio::task::spawn_blocking(crate::discord::principal)
        .await
        .ok()
        .flatten()
        .is_some();
    if ja_aberto {
        return "discord-aberto\n".into();
    }

    sessao.rearmar(Instant::now());
    socks::log::linha(if sessao.pausada() {
        "o atalho avisou que o Discord vai abrir; a correção está pausada"
    } else {
        "o atalho avisou que o Discord vai abrir; janela armada"
    });

    let fim = Instant::now() + ESPERA_PISCINA;
    while piscina.quantidade() == 0 && Instant::now() < fim {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    format!("pronto {}\n", piscina.quantidade())
}

/// O lado do atalho: avisa o serviço e espera a resposta. Erro quer dizer
/// serviço fora do ar ou mudo.
pub fn anunciar_abertura() -> Result<Resposta> {
    let mut conexao = std::os::unix::net::UnixStream::connect(caminho_socket())
        .context("o serviço não respondeu")?;
    conexao.set_write_timeout(Some(FOLGA))?;
    conexao.set_read_timeout(Some(ESPERA_PISCINA + FOLGA))?;
    conexao.write_all(b"abrindo\n")?;

    let mut linha = String::new();
    BufReader::new(conexao).read_line(&mut linha)?;
    ler_resposta(&linha)
}

/// Manda `pausar` ou `retomar` ao serviço e espera o `ok`.
pub fn enviar(comando: &str) -> Result<()> {
    let mut conexao = std::os::unix::net::UnixStream::connect(caminho_socket())
        .context("o serviço não respondeu")?;
    conexao.set_write_timeout(Some(FOLGA))?;
    conexao.set_read_timeout(Some(FOLGA))?;
    conexao.write_all(format!("{comando}\n").as_bytes())?;

    let mut linha = String::new();
    BufReader::new(conexao).read_line(&mut linha)?;
    match linha.trim() {
        "ok" => Ok(()),
        outra => bail!("resposta inesperada do serviço: {outra:?}"),
    }
}

fn ler_resposta(linha: &str) -> Result<Resposta> {
    let linha = linha.trim();
    if linha == "discord-aberto" {
        return Ok(Resposta::DiscordAberto);
    }
    match linha.strip_prefix("pronto ").map(str::parse) {
        Some(Ok(n)) => Ok(Resposta::Pronto(n)),
        _ => bail!("resposta inesperada do serviço: {linha:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_as_respostas_do_servico() {
        assert_eq!(ler_resposta("pronto 7\n").unwrap(), Resposta::Pronto(7));
        assert_eq!(ler_resposta("pronto 0").unwrap(), Resposta::Pronto(0));
        assert_eq!(
            ler_resposta("discord-aberto\n").unwrap(),
            Resposta::DiscordAberto
        );
        assert!(ler_resposta("").is_err());
        assert!(ler_resposta("pronto muitos").is_err());
        assert!(ler_resposta("erro comando desconhecido: x").is_err());
    }
}
