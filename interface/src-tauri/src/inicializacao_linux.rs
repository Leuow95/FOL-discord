//! Inicialização e desinstalação da janela no Linux.
//!
//! As mesmas funções que `inicializacao.rs` oferece no Windows, para que
//! `main.rs` e `servico.rs` não precisem saber em que sistema estão:
//!
//! - a "tarefa" que sobe a janela na bandeja é um `.desktop` em
//!   `~/.config/autostart`, que todo ambiente gráfico que segue a
//!   especificação XDG abre no login;
//! - "instalada" quer dizer aberta de um AppImage — é o `$APPIMAGE` que dá o
//!   caminho que sobrevive ao fim desta execução. O executável em si mora num
//!   ponto de montagem temporário que some quando a janela fecha;
//! - o desinstalador é o próprio núcleo, `fol-discord desinstalar`, que segue
//!   o manifesto da instalação. O AppImage é um arquivo da pessoa, e quem o
//!   apaga é ela.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// Marca do `.desktop` que esta janela escreveu. Um autostart de mesmo nome
/// sem ela é de outra pessoa, e não é apagado.
const MARCA: &str = "X-FOL-discord-janela=true";
const NOME_ARQUIVO: &str = "fol-discord-janela.desktop";

fn caminho_autostart() -> PathBuf {
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
        });
    config.join("autostart").join(NOME_ARQUIVO)
}

/// O AppImage de onde esta janela foi aberta. O runtime do AppImage é quem
/// define a variável, com o caminho absoluto do arquivo.
fn appimage() -> Option<PathBuf> {
    env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_file())
}

/// Aspas e escapes da linha `Exec` de um `.desktop`: dentro de aspas duplas,
/// `"`, `` ` ``, `$` e `\` levam barra. O `%` é dos códigos de campo e vira
/// `%%`. Sem isto um AppImage numa pasta com espaço não abriria no login.
fn exec_escapado(caminho: &Path) -> String {
    let mut saida = String::from("\"");
    for c in caminho.to_string_lossy().chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                saida.push('\\');
                saida.push(c);
            }
            '%' => saida.push_str("%%"),
            _ => saida.push(c),
        }
    }
    saida.push('"');
    saida
}

fn conteudo_autostart(appimage: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=FOL-discord\n\
         Comment=Ícone do FOL-discord na bandeja\n\
         Exec={} --bandeja\n\
         Terminal=false\n\
         X-GNOME-Autostart-enabled=true\n\
         {MARCA}\n",
        exec_escapado(appimage)
    )
}

/// Aberta de um AppImage. Em `cargo tauri dev` não há caminho estável para
/// pôr no autostart, como no Windows não há fora do setup.
pub fn interface_instalada(_atual: &Path) -> bool {
    appimage().is_some()
}

/// O autostart existe, é nosso e abre este mesmo AppImage. Um AppImage
/// movido de pasta deixa um autostart que aponta para o nada: isso não é
/// "ligado", e a próxima abertura o reescreve.
pub fn tarefa_ativa(_interface: &Path) -> bool {
    let Some(appimage) = appimage() else {
        return false;
    };
    fs::read_to_string(caminho_autostart())
        .is_ok_and(|texto| texto == conteudo_autostart(&appimage))
}

pub fn ativar_tarefa(_interface: &Path, _servico: &Path) -> Result<(), String> {
    let appimage = appimage().ok_or_else(|| {
        "a inicialização automática só funciona com a janela aberta pelo AppImage".to_string()
    })?;
    let caminho = caminho_autostart();
    if let Ok(texto) = fs::read_to_string(&caminho) {
        if !texto.contains(MARCA) {
            return Err(format!(
                "{} pertence a outro programa e não foi alterado",
                caminho.display()
            ));
        }
    }
    if let Some(pasta) = caminho.parent() {
        fs::create_dir_all(pasta)
            .map_err(|e| format!("não consegui criar a pasta de autostart: {e}"))?;
    }
    fs::write(&caminho, conteudo_autostart(&appimage))
        .map_err(|e| format!("não consegui ligar a inicialização automática: {e}"))
}

pub fn desativar_tarefa() -> Result<(), String> {
    let caminho = caminho_autostart();
    match fs::read_to_string(&caminho) {
        Ok(texto) if texto.contains(MARCA) => fs::remove_file(&caminho)
            .map_err(|e| format!("não consegui desligar a inicialização automática: {e}")),
        Ok(_) => Err(format!(
            "{} pertence a outro programa e não foi alterado",
            caminho.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("não consegui ler a inicialização automática: {e}")),
    }
}

/// Tira o autostart da janela e devolve o comando que desfaz o resto. O
/// autostart sai antes porque a janela fecha logo depois de disparar o
/// comando, e o núcleo não sabe dele.
pub fn comando_desinstalador() -> Result<Command, String> {
    desativar_tarefa()?;
    let nucleo = crate::servico::executavel_instalado();
    if !nucleo.is_file() {
        return Err("o serviço não está instalado".into());
    }
    let mut comando = Command::new(nucleo);
    comando
        .arg("desinstalar")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(comando)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_aguenta_espaco_e_simbolos_no_caminho() {
        assert_eq!(
            exec_escapado(Path::new("/home/ana/Meus Apps/FOL.AppImage")),
            "\"/home/ana/Meus Apps/FOL.AppImage\""
        );
        assert_eq!(
            exec_escapado(Path::new("/home/a$b/100%/x\"y.AppImage")),
            "\"/home/a\\$b/100%%/x\\\"y.AppImage\""
        );
    }

    #[test]
    fn autostart_abre_o_appimage_na_bandeja_e_leva_a_marca() {
        let texto = conteudo_autostart(Path::new("/home/ana/FOL.AppImage"));
        assert!(texto.starts_with("[Desktop Entry]\n"));
        assert!(texto.contains("\nExec=\"/home/ana/FOL.AppImage\" --bandeja\n"));
        assert!(texto.contains(MARCA));
    }
}
