//! Encontra e encerra processos pela API do Windows, sem chamar utilitário externo.
//!
//! O caminho óbvio seria `tasklist` e `taskkill`. Os dois funcionam, e os dois
//! são exatamente o que um antivírus observa numa detonação: um processo sem
//! janela que enumera a lista de processos e mata um programa de terceiros por
//! força bruta. Não é o que este programa faz — ele fecha e reabre o Discord,
//! e encerra cópias antigas de si mesmo — mas é o que a heurística vê.
//!
//! Falar direto com a API custa o mesmo, tira dois binários do sistema da
//! árvore de processos e ainda corrige um defeito real: o `tasklist` era lido
//! pela saída em texto, que muda com o idioma do Windows.
//!
//! No Linux a mesma interface lê o `/proc` e fecha com sinais — ver `imp`.

/// Um processo visto na lista do Windows: quem ele é e quem o criou. O pai é
/// o PID que o Windows anotou na criação; se esse pai já morreu, o número
/// pode ter sido reaproveitado por outro programa qualquer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Processo {
    pub pid: u32,
    pub pai: u32,
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE},
        Storage::FileSystem::SYNCHRONIZE,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                GetProcessTimes, OpenProcess, TerminateProcess, WaitForSingleObject,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
            },
        },
    };

    use super::Processo;

    /// Quanto esperar cada processo morrer de fato. O `taskkill` que estava
    /// aqui antes não esperava nada — quem chamava dormia três segundos e
    /// torcia. Esperar pelo handle acerta sempre e costuma voltar bem antes.
    const ESPERA_MS: u32 = 5_000;

    /// Todos os processos cujo nome de imagem casa com `nome`, sem diferenciar
    /// maiúsculas — é assim que o Windows compara nome de executável.
    ///
    /// Volta vazio quando o retrato da lista falha, o que acontece de vez em
    /// quando sob carga. Quem depende de "não há nenhum" precisa tolerar isso.
    pub fn processos_por_nome(nome: &str) -> Vec<Processo> {
        let procurado: Vec<u16> = std::ffi::OsStr::new(nome).encode_wide().collect();
        let mut achados = Vec::new();

        // SAFETY: o snapshot é fechado em todos os caminhos de saída, e a
        // entrada tem `dwSize` preenchido como a API exige.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return achados;
            }

            let mut entrada: PROCESSENTRY32W = std::mem::zeroed();
            entrada.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

            if Process32FirstW(snapshot, &mut entrada) != 0 {
                loop {
                    if mesmo_nome(&entrada.szExeFile, &procurado) {
                        achados.push(Processo {
                            pid: entrada.th32ProcessID,
                            pai: entrada.th32ParentProcessID,
                        });
                    }
                    if Process32NextW(snapshot, &mut entrada) == 0 {
                        break;
                    }
                }
            }

            CloseHandle(snapshot);
        }

        achados
    }

    /// Hora em que o processo nasceu, como o Windows a guarda: centenas de
    /// nanossegundos desde 1601. `None` se ele já sumiu ou não deixa
    /// perguntar — e aí quem chama se vira só com o PID.
    pub fn criado_em(pid: u32) -> Option<u64> {
        // SAFETY: o handle é fechado logo abaixo, e só é usado quando a
        // abertura devolveu algo não nulo. As quatro estruturas são
        // preenchidas pela API antes de serem lidas.
        unsafe {
            let processo = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if processo.is_null() {
                return None;
            }
            let mut criacao: FILETIME = std::mem::zeroed();
            let mut saida: FILETIME = std::mem::zeroed();
            let mut nucleo: FILETIME = std::mem::zeroed();
            let mut usuario: FILETIME = std::mem::zeroed();
            let ok = GetProcessTimes(processo, &mut criacao, &mut saida, &mut nucleo, &mut usuario);
            CloseHandle(processo);
            (ok != 0).then(|| {
                (u64::from(criacao.dwHighDateTime) << 32) | u64::from(criacao.dwLowDateTime)
            })
        }
    }

    /// Encerra cada PID e espera ele sair. Falha individual é silenciosa de
    /// propósito: o processo pode ter morrido sozinho no meio do caminho, ou
    /// pertencer a outra sessão — nenhum dos dois é motivo para abortar o resto.
    pub fn encerrar_todos(pids: &[u32]) {
        for pid in pids {
            // SAFETY: o handle é fechado logo abaixo, e só é usado quando a
            // abertura devolveu algo não nulo.
            unsafe {
                let processo = OpenProcess(PROCESS_TERMINATE | SYNCHRONIZE, 0, *pid);
                if processo.is_null() {
                    continue;
                }
                TerminateProcess(processo, 1);
                WaitForSingleObject(processo, ESPERA_MS);
                CloseHandle(processo);
            }
        }
    }

    /// `szExeFile` é um buffer fixo terminado em NUL; comparar o buffer inteiro
    /// acharia lixo depois do nome.
    fn mesmo_nome(bruto: &[u16; 260], procurado: &[u16]) -> bool {
        let fim = bruto.iter().position(|c| *c == 0).unwrap_or(bruto.len());
        let nome = &bruto[..fim];
        nome.len() == procurado.len()
            && nome
                .iter()
                .zip(procurado)
                .all(|(a, b)| caixa_baixa(*a) == caixa_baixa(*b))
    }

    fn caixa_baixa(c: u16) -> u16 {
        match u8::try_from(c) {
            Ok(b) => u16::from(b.to_ascii_lowercase()),
            Err(_) => c,
        }
    }
}

/// No Linux a lista de processos é o `/proc`: cada processo é uma pasta, e o
/// `stat` dela traz nome, pai e hora de nascimento numa linha só. Ler arquivo
/// não pede permissão especial nem utilitário externo.
#[cfg(target_os = "linux")]
mod imp {
    use std::time::{Duration, Instant};

    use super::Processo;

    /// Quanto esperar o SIGTERM antes de partir para o SIGKILL. O Electron
    /// trata o SIGTERM como "sair do aplicativo" e grava o que precisa;
    /// cortar antes disso arrisca o Discord abrir na próxima vez pedindo login.
    const PRAZO_TERM: Duration = Duration::from_secs(5);
    const PRAZO_KILL: Duration = Duration::from_secs(2);

    /// O que interessa de `/proc/<pid>/stat`.
    #[derive(Debug, PartialEq, Eq)]
    pub struct Stat {
        pub nome: String,
        pub estado: char,
        pub pai: u32,
        /// Campo 22: quando o processo nasceu, em tiques desde o boot. É o
        /// equivalente da hora de criação do Windows — e o Linux também
        /// reaproveita PIDs.
        pub nasceu: u64,
    }

    /// Lê a linha de `/proc/<pid>/stat`.
    ///
    /// O nome (`comm`) vem entre parênteses e pode conter espaços e
    /// parênteses — um programa pode se chamar `a) b (c`. Por isso o nome vai
    /// do primeiro `(` ao **último** `)`, e os campos numéricos são contados a
    /// partir dali, nunca separando a linha inteira por espaço.
    pub fn ler_stat(linha: &str) -> Option<Stat> {
        let abre = linha.find('(')?;
        let fecha = linha.rfind(')')?;
        if fecha < abre {
            return None;
        }
        let nome = linha[abre + 1..fecha].to_string();
        // Depois do `)` vem o campo 3 (estado); o campo N fica no índice N-3.
        let campos: Vec<&str> = linha[fecha + 1..].split_whitespace().collect();
        Some(Stat {
            nome,
            estado: campos.first()?.chars().next()?,
            pai: campos.get(1)?.parse().ok()?,
            nasceu: campos.get(19)?.parse().ok()?,
        })
    }

    fn stat_de(pid: u32) -> Option<Stat> {
        ler_stat(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
    }

    /// O `comm` é só um rótulo: um script chamado `discord` também aparece
    /// como `discord`, e ser pai do Discord de verdade o faria passar por
    /// principal. O executável desempata. Quando o binário foi trocado com o
    /// processo vivo — atualização do `.deb` —, o link ganha " (deleted)" no
    /// fim. Sem permissão para ler o link, vale o nome.
    fn executavel_confere(pid: u32, nome: &str) -> bool {
        match std::fs::read_link(format!("/proc/{pid}/exe")) {
            Ok(caminho) => caminho
                .to_string_lossy()
                .trim_end_matches(" (deleted)")
                .rsplit('/')
                .next()
                == Some(nome),
            Err(_) => true,
        }
    }

    /// Todos os processos cujo `comm` é exatamente `nome`. No Linux nome de
    /// executável diferencia maiúsculas, então não há comparação frouxa.
    ///
    /// Processo que some entre listar a pasta e ler o `stat` simplesmente não
    /// entra — o `/proc` é um retrato em movimento.
    pub fn processos_por_nome(nome: &str) -> Vec<Processo> {
        let Ok(pasta) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        pasta
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
            .filter_map(|pid| {
                let stat = stat_de(pid)?;
                (stat.nome == nome && executavel_confere(pid, nome))
                    .then_some(Processo { pid, pai: stat.pai })
            })
            .collect()
    }

    pub fn criado_em(pid: u32) -> Option<u64> {
        stat_de(pid).map(|s| s.nasceu)
    }

    /// Ainda é o mesmo processo, e ainda está vivo? Zumbi já morreu — só
    /// falta o pai recolher, e isso não é com a gente. A hora de nascimento
    /// impede que um PID reaproveitado no meio da espera leve o SIGKILL.
    fn vivo(pid: u32, nasceu: Option<u64>) -> bool {
        match stat_de(pid) {
            None => false,
            Some(s) => s.estado != 'Z' && nasceu.is_none_or(|n| n == s.nasceu),
        }
    }

    fn sinal(pid: u32, sinal: libc::c_int) {
        // PID 0 e negativos mandariam o sinal para um grupo inteiro de
        // processos. Nenhum processo de verdade tem esses números.
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return;
        };
        if pid <= 0 {
            return;
        }
        // SAFETY: `kill` não lê nem escreve memória do nosso processo; o pior
        // caso é um erro (processo já saiu, ou é de outro usuário), que é
        // ignorado de propósito.
        unsafe {
            libc::kill(pid, sinal);
        }
    }

    fn esperar_sairem(alvos: &[(u32, Option<u64>)], prazo: Duration) -> bool {
        let fim = Instant::now() + prazo;
        loop {
            if alvos.iter().all(|(pid, nasceu)| !vivo(*pid, *nasceu)) {
                return true;
            }
            if Instant::now() >= fim {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// SIGTERM em todos, e SIGKILL em quem não saiu no prazo. Volta só quando
    /// eles saíram de fato (ou o prazo do SIGKILL acabou): reabrir cedo demais
    /// faz o Discord novo achar o antigo e só passar o foco para ele.
    pub fn encerrar_todos(pids: &[u32]) {
        let alvos: Vec<(u32, Option<u64>)> = pids.iter().map(|p| (*p, criado_em(*p))).collect();
        for (pid, _) in &alvos {
            sinal(*pid, libc::SIGTERM);
        }
        if esperar_sairem(&alvos, PRAZO_TERM) {
            return;
        }
        for (pid, nasceu) in &alvos {
            if vivo(*pid, *nasceu) {
                sinal(*pid, libc::SIGKILL);
            }
        }
        esperar_sairem(&alvos, PRAZO_KILL);
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// No formato de um Discord Snap: o principal, filho do `systemd --user`.
        const DISCORD: &str = "8468 (Discord) S 2963 8468 2963 0 -1 4194560 263011 \
            1406 2 0 4157 1081 1 0 20 0 46 0 612034 1214263296 69741 \
            18446744073709551615 1 1 0 0 0 0 0 4098 1098993919 0 0 0 17 5 0 0 0 0 0";

        #[test]
        fn le_nome_pai_e_nascimento() {
            assert_eq!(
                ler_stat(DISCORD),
                Some(Stat {
                    nome: "Discord".into(),
                    estado: 'S',
                    pai: 2963,
                    nasceu: 612_034,
                })
            );
        }

        #[test]
        fn nome_com_espacos_e_parenteses_nao_desalinha_os_campos() {
            let linha = DISCORD.replace("(Discord)", "(a) b (c d)");
            let stat = ler_stat(&linha).expect("linha válida");
            assert_eq!(stat.nome, "a) b (c d");
            assert_eq!(stat.pai, 2963);
            assert_eq!(stat.nasceu, 612_034);
        }

        #[test]
        fn linha_truncada_nao_vira_processo() {
            assert_eq!(ler_stat("8468 (Discord) S 2963"), None);
            assert_eq!(ler_stat(""), None);
            assert_eq!(ler_stat("8468 )Discord( S 1"), None);
        }

        #[test]
        fn o_proprio_processo_aparece_com_a_hora_certa() {
            let eu = std::process::id();
            let stat = stat_de(eu).expect("o /proc mostra o próprio processo");
            assert_eq!(criado_em(eu), Some(stat.nasceu));
            assert!(vivo(eu, Some(stat.nasceu)));
            // Mesmo PID, outra hora de nascimento: é outro processo.
            assert!(!vivo(eu, Some(stat.nasceu + 1)));
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    use super::Processo;

    pub fn processos_por_nome(_nome: &str) -> Vec<Processo> {
        Vec::new()
    }

    pub fn criado_em(_pid: u32) -> Option<u64> {
        None
    }

    pub fn encerrar_todos(_pids: &[u32]) {}
}

pub use imp::{criado_em, encerrar_todos, processos_por_nome};

/// Só os PIDs, para quem não se importa com a árvore.
#[cfg(windows)]
pub fn pids_por_nome(nome: &str) -> Vec<u32> {
    processos_por_nome(nome).into_iter().map(|p| p.pid).collect()
}

/// Atalho para o caso mais comum: encerrar tudo que atende por um nome.
/// No Linux o Discord é fechado pelo principal, não pelo nome — ver
/// `discord::encerrar`.
#[cfg(windows)]
pub fn encerrar_por_nome(nome: &str) {
    encerrar_todos(&pids_por_nome(nome));
}
