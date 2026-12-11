[日本語](README.ja.md) | [English](README.md) | [简体中文](README.zh-CN.md) | [繁體中文](README.zh-TW.md) | [한국어](README.ko.md) | [Español](README.es.md) | [Français](README.fr.md) | [Deutsch](README.de.md) | **Português (Brasil)**

# Scriptura

O Scriptura mantém `AGENTS.md` / `DESIGN.md` / `README.md` (e, como opções ativadas por adesão, `CHANGELOG.md` (exceto nos repositórios que você marcar como sites) e documentos personalizados definidos pelo usuário) em segundo plano depois que você faz push nos seus próprios repositórios. Ele é iniciado por hooks do Claude Code (logo após um `git push` executado pela ferramenta Bash ou PowerShell e ao iniciar uma sessão, para recuperar o que tenha sido perdido), e seu worker de manutenção é a CLI do Claude Code (por padrão `claude -p --model claude-sonnet-5-5 --effort medium`).

- **Seguro por padrão.** Nada é executado até que você indique uma pasta monitorada com `scriptura watch add --path <pasta>` (ou na interface administrativa); somente os pushes para repositórios dentro dessas pastas são processados. Não há etapa de revisão: após cada push o worker atualiza os documentos alvo e o Scriptura faz commit e push automaticamente, e uma verificação posterior à manutenção se recusa a fazer commit de qualquer coisa que não sejam os documentos alvo. O registro de repositórios (`enable` / `disable`), o registro de consentimento e o antigo modo `propose` (propostas de atualização) foram removidos; veja "Migração das configurações antigas".
- As configurações são lidas somente de um único arquivo na pasta pessoal do usuário (`config.toml`) e da pasta `templates/` ao lado dele. Ativação ou configuração por arquivos dentro de um repositório nunca é lida (para que o simples fato de clonar o repositório de outra pessoa jamais possa iniciar um comportamento automático).
- As configurações também podem ser editadas em `scriptura ui` (a interface administrativa no navegador, descrita abaixo).

## Instalação

### Plugin (recomendado)

Instalá-lo como plugin do Claude Code traz junto o hook e as skills de operação (como `/scriptura:setup`). O binário `scriptura` vem incluído no plugin (no Windows é `bin/scriptura.exe`; no macOS / Linux o launcher `bin/scriptura` seleciona o binário em `libexec/`. Mesmo no Windows, quando o hook passa pelo sh do Git Bash, o mesmo launcher repassa a execução para `bin/scriptura.exe`). Veja `xtask/` (`cargo run --manifest-path xtask/Cargo.toml --locked -- package`) para saber como a distribuição é construída.

### Edição Setup (atualização automática)

Executar `ScripturaApp-win-Setup.exe` (Windows), `ScripturaApp-osx-Setup.pkg` (macOS) ou o AppImage `ScripturaApp-linux-x64.AppImage` / `ScripturaApp-linux-arm64.AppImage` (Linux x64 / arm64) instala por usuário, sem direitos de administrador (no Windows o local de instalação é `%LOCALAPPDATA%\ScripturaApp\current\scriptura.exe`). As atualizações são servidas a partir de `https://scriptura-updates.kagayoi.com` (feeds Velopack chamados `releases.<channel>.json`, com os canais `win` / `osx` / `linux-x64` / `linux-arm64`). A distribuição para Windows é assinada com um certificado Certum, e a distribuição para macOS é assinada com um Developer ID e notarizada. Requisitos: macOS 11 ou posterior em Apple Silicon (Intel não é suportado); Linux com glibc 2.39 ou posterior.

- **O registro é automático**: no momento da instalação (o hook de instalação no Windows; a primeira execução sem argumentos após a instalação no macOS e no Linux), o hook no `settings.json` do Claude Code passa a apontar para o executável da edição Setup. Somente os hooks do próprio Scriptura são substituídos (um hook que aponta para a antiga instalação standalone `%LOCALAPPDATA%\Programs\Scriptura\bin\scriptura.exe` é substituído pelo da edição Setup, e os arquivos antigos não são apagados). No Windows, o hook é registrado na forma exec (`command` é um caminho absoluto com `/` como separador e `args` é `["hook"]`), portanto inicia mesmo sem o Git Bash (requer Claude Code 2.1.139 ou posterior); um registro do Windows na forma antiga é substituído automaticamente na atualização. No macOS e no Linux, o hook continua sendo um comando de shell (`"<caminho>" hook`), que funciona com qualquer versão do Claude Code; um registro existente não é reescrito.
- **Evitando duplicidade com o plugin**: se `scriptura@*` estiver habilitado em `enabledPlugins` do `settings.json`, a edição Setup não se registra no `settings.json` (senão a manutenção rodaria duas vezes). Escolha entre continuar usando o plugin ou desabilitar o plugin e migrar para a edição Setup. Depois que você o desabilitar, o registro acontece automaticamente em uma execução sem argumentos ou no próximo logon.
- **Atualização automática (ativada por padrão)**: depois que a manutenção de um hook termina, ele verifica se há uma nova versão no máximo uma vez por dia (limitado a 24 horas tanto para sucessos quanto para falhas) e apenas a baixa. **Ela só é aplicada no logon**: `scriptura update-apply`, executado no logon (no Windows o valor Run do HKCU `<packId> Update`; no macOS o LaunchAgent `com.kagayoi.<packId>.update`; no Linux a entrada de autostart XDG `com.kagayoi.<packId>.update.desktop`), verifica que nenhum hook do Scriptura nem a interface administrativa estão em execução e confere o signatário; em seguida aplica a atualização sem reinício. Se algo estiver em execução, ele não faz nada e deixa a atualização para o próximo logon (assim um hook no meio de uma manutenção nunca é encerrado). Também é possível aplicá-lo sob demanda com "Instalar a atualização" na interface administrativa (abaixo). Enquanto uma atualização está sendo aplicada, não começam nem a manutenção do hook, nem o `run-now`, nem a verificação automática de atualizações.
- O estado fica na pasta de estado (descrita abaixo): `app-update.json` (`auto_update` e os horários da última verificação / falha), `app-update.log` (para diagnóstico) e `setup-registration.json` (o resultado do registro).

```powershell
scriptura update                 # show the auto-update setting, the last check, and the downloaded version
scriptura update --check         # ignore throttling and check/download now (applied at the next logon, or by running update-apply manually)
scriptura update --auto off      # turn auto-update off (on turns it back on)
scriptura update-apply           # apply a downloaded update (normally runs automatically at logon)
scriptura uninstall-setup        # preview removing the Setup edition's registration (hook and logon apply)
scriptura uninstall-setup --apply
```

O macOS e o Linux não têm desinstalador, então execute `scriptura uninstall-setup --apply` antes de mover o `.app` para a Lixeira (ou apagar o AppImage). No Windows, desinstalar em "Configurações > Aplicativos" faz a mesma remoção automaticamente. Em ambos os casos, somente o hook que aponta para si mesmo (correspondência exata do caminho completo) e o registro de logon são removidos; o `config.toml` e a pasta de estado são mantidos.

### `install` / `connect` standalone (avançado)

```powershell
Set-Location D:\Dev\Scriptura
cargo build --release
.\target\release\scriptura.exe install                       # place it at a fixed per-user path
& "$env:LOCALAPPDATA\Programs\Scriptura\bin\scriptura.exe" connect claude-code          # preview the registration
& "$env:LOCALAPPDATA\Programs\Scriptura\bin\scriptura.exe" connect claude-code --apply  # register in settings.json
```

`connect claude-code --apply` registra o caminho de instalação fixo no hook do `settings.json` do Claude Code (`CLAUDE_CONFIG_DIR` ou `~/.claude`). Ele substitui, hook por hook, apenas os hooks que chamam os hooks antigos do Scriptura (outros hooks que compartilham a mesma entrada são mantidos), e deixa todas as demais configurações intactas. No Windows, o hook é registrado na forma exec (`command` é o caminho absoluto do executável com `/` como separador e `args` é `["hook"]`); como não passa por um shell, o Git Bash não é necessário (requer Claude Code 2.1.139 ou posterior). Um registro do Windows na forma antiga (uma única string `"<caminho>" hook`) é substituído ao executar `--apply` de novo. No macOS e no Linux, registra-se, como antes, um comando de shell (`"<caminho>" hook`). `args` na saída de `--json` só aparece no Windows. Só conta como hook do Scriptura o que tem como executável `scriptura(.exe)` e a forma exec (`args` exatamente `["hook"]`) ou a forma antiga (`<executable> hook`); outras ferramentas que apenas têm scriptura no caminho não são afetadas. Se `settings.json` for um link simbólico, o arquivo de destino é reescrito e o link é mantido. Se for alterado por outro processo durante a gravação, nada é gravado e um erro é retornado (execute de novo). Antes da primeira alteração ele cria `settings.json.scriptura-backup`, e não reescreve um JSON quebrado.

O registro anterior usava um hook Stop, que dispara a cada turno. `--apply` e o registro da edição Setup removem o antigo hook Stop do Scriptura e registram no lugar três hooks: PostToolUse e PostToolUseFailure (este dispara quando um comando como `git push && gh pr create` falha depois do push) para comandos com `push` das ferramentas Bash e PowerShell, e SessionStart em `startup` / `resume`; `--remove` remove tanto os antigos quanto os novos. Os hooks após um comando são filtrados por uma regra de permissão por ferramenta, `Bash(* push*)` (e `PowerShell(* push*)`), de modo que `git push`, `git -C <path> push`, `FOO=1 git push`, `bash -lc 'git push'` e `make push` correspondem todos; uma correspondência extra como `echo push x` simplesmente não encontra nenhum push novo e não faz nada. Esses hooks são assíncronos; se outra manutenção estiver em execução, primeiro registram o repositório como "em espera" no banco de estado e depois esperam até 25 minutos que ela termine. Quando a manutenção em execução termina, o hook dela processa a fila de espera, do mais antigo ao mais recente, depois do seu próprio trabalho, de modo que um push que não conseguiu esperar o bastante ou que foi ignorado pelo prazo também é processado depois. Pushes consecutivos para o mesmo repositório são reunidos em uma única manutenção com o HEAD mais recente. Se uma manutenção parar no meio por causa de um novo commit ou push, a próxima assume e faz o commit dos documentos restantes quando todas as condições forem atendidas: o novo commit não toca nesse documento, ele não foi editado depois do término, não há nada em staged e as verificações rígidas não são violadas (inclui edições não commitadas que você fez enquanto o worker rodava). `run-now` continua recusando imediatamente quando outra manutenção está em execução. Um push feito fora do Claude Code, ou para um repositório diferente do diretório de trabalho da sessão (`git -C <outro caminho> push`), é recuperado na próxima vez que uma sessão for iniciada nesse repositório. O hook Stop antigo continua sendo aceito (sem espera) e, quando o Scriptura é chamado por ele, migra por conta própria o registro antigo do settings.json em nível de usuário para os novos hooks, uma única vez, e avisa com uma mensagem (uma cópia fica em `settings.json.scriptura-migration-backup[-N]`; os `.claude/settings*.json` do projeto nunca são alterados e um registro removido com `--remove` não é restaurado). Com o plugin scriptura ativado, apenas remove o hook antigo em vez de adicionar os novos. A edição Setup migra pelo seu próprio registro.

Ao migrar para o plugin, remova o registro standalone para que a manutenção não rode duas vezes (isso remove apenas as entradas do Scriptura e não toca em outras configurações).

```powershell
scriptura connect claude-code --remove           # preview
scriptura connect claude-code --remove --apply   # write
```

O worker não herda as configurações de relay da sessão do desktop, então execute `claude auth login` na CLI standalone antes. A CLI usada é a da configuração `worker.claude_path`; caso contrário, o `claude` no PATH (`claude.exe` no Windows) e, no Windows, adicionalmente o `%LOCALAPPDATA%\Claude-Data\claude_*\claude-code\<version>\<hash>\claude.exe` mais recente incluído no aplicativo Claude para desktop.

## Primeira configuração

Indique como pasta monitorada uma pasta que contenha os repositórios que você quer manter (a pasta que reúne seus repositórios ou um único repositório). Não é preciso registrar os repositórios um a um. Faça uma das seguintes opções.

- Se você instalou o plugin: execute `/scriptura:setup` no Claude Code (ele pede que você confirme no chat que os documentos terão commit e push automáticos e, em seguida, executa `scriptura watch add`).
- Diretamente pela linha de comando:

```powershell
scriptura watch add --path D:\Dev
```

`--path` é o caminho absoluto de uma pasta existente. Um repositório só é mantido se a raiz dele, recebida pelo hook, estiver dentro dessa pasta (inclusive quando for igual; a comparação é por segmento de caminho e, no Windows, sem diferenciar maiúsculas de minúsculas), não estiver dentro de uma exclusão (`watch exclude add --path <pasta>`, incluindo o que há dentro; `pause` faz o mesmo) e o branch atual for um branch alvo (por padrão `main` e `master`; altere com `watch branches set <branch>...`). As pastas não são varridas e os submódulos ficam de fora. As operações que ampliam o alcance (adicionar uma pasta, remover uma exclusão, adicionar um branch, restaurar o histórico) gravam o momento no banco de estado, e os pushes anteriores nunca são processados depois (`run-now` não é afetado). A partir daí, os documentos passam por commit e push automáticos após cada push que se enquadre (veja "Custo e transmissão de dados"). Os antigos `scriptura enable` / `disable` e as opções `--mode` e `--accept-consent` foram removidos e são recusados com um erro.

## Arquivo de configuração

| SO | Local |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Scriptura\config.toml` |
| macOS | `~/Library/Application Support/Scriptura/config.toml` |
| Linux | `$XDG_CONFIG_HOME/scriptura/config.toml` (padrão `~/.config/scriptura/config.toml`) |

Você pode substituí-lo com `SCRIPTURA_CONFIG` (um caminho absoluto de arquivo) ou `SCRIPTURA_HOME` (`<SCRIPTURA_HOME>/config.toml`). Normalmente ele é reescrito por `watch` / `pause` / `resume` e pela interface administrativa, então você não precisa editá-lo à mão. Uma configuração quebrada, chaves desconhecidas ou um `schema` novo demais recaem em "não fazer nada", e comandos como `watch add` falham sem reescrevê-la.

A gravação sempre escreve `schema = 4`. Um arquivo com `schema` de 1 a 3 ou sem essa chave (escrito por uma versão anterior do Scriptura) é lido como formato antigo e convertido na leitura (os registros de repositórios não são mantidos; veja "Migração das configurações antigas"); um schema mais novo que 4 volta para "não fazer nada". Versões anteriores do Scriptura que leiam um arquivo schema 4 também não fazem nada; por isso, se você usa o plugin e a edição Setup ao mesmo tempo, atualize os dois.

```toml
schema = 4

[watch]
folders = ["D:/Dev"]                            # watched folders (absolute paths; empty or omitted means do nothing; at most 64)
exclude = ["D:/Dev/Scratch"]                    # excluded including everything below (replaces pausing; at most 64)
branches = ["main", "master"]                   # target branches (main and master if omitted)

[defaults]
documents = ["AGENTS.md", "DESIGN.md", "README.md"]
exclude = ["private/**"]                        # ADDED to the default sensitive patterns (patterns containing `)`, whitespace, or control characters are not allowed)

[worker]
model = "claude-sonnet-5-5"
effort = "medium"
timeout_secs = 1200                             # 60..=1500 (shorter than the hook's 1800 seconds)
permission = "restricted"                       # restricted / bypass
claude_path = ""                                # empty means search PATH (an absolute path if specified)
```

`folders` e `exclude` são caminhos absolutos; um caminho relativo, uma entrada vazia ou uma duplicata (após a normalização) invalida toda a configuração e nada é executado. `defaults.documents`, `[kinds.*]` e `[worker]` são comuns a todos os repositórios monitorados e não podem ser alterados por repositório.

## Tipos de documento

Os documentos a manter são gerenciados como "tipos".

Na interface administrativa, as mesmas configurações são editadas em Configurações > Documentos, que também define os documentos alvo padrão (`defaults.documents`). Na tabela de tipos, é possível alterar de uma vez os limites (`max_chars` / `max_bytes`), o momento (`timing.when`) e a divisão (`allow_split`, `split_hint_percent`); os demais campos também podem ser salvos de uma vez na lista, abrindo os «Detalhes» de cada linha (a tela aberta pelo nome do tipo altera os mesmos campos e é a única que edita o conteúdo do modelo).

| Tipo | Alvo | Padrão |
| --- | --- | --- |
| `agents` / `design` / `readme` | Como antes (`AGENTS.md` e a substituição pessoal, `AGENTS.md` / `DESIGN.md` com escopo, o `README.md` da raiz) | Habilitado (o padrão de `defaults.documents` continua sendo estes 3 tipos) |
| `changelog` | O `CHANGELOG.md` da raiz | **Opt-in** (somente quando `CHANGELOG.md` está listado em `documents`) |
| Personalizado (`[kinds.<id>]`) | Documentos listados em caminhos fixos em `paths` (até 20 tipos; um id começa com letra minúscula e é composto por letras minúsculas, dígitos e hifens, com no máximo 32 caracteres) | Somente quando o id está listado em `documents` |

Os tipos alvo são listados em `defaults.documents`, seja pelo nome do documento (`"CHANGELOG.md"`) ou pelo id (`"changelog"`; para tipos personalizados, o id). Uma configuração com apenas os 3 tipos originais se comporta exatamente como antes se você não escrever nenhuma configuração por tipo (o prompt passado ao worker também é idêntico).

### Configurações por tipo (`[kinds.<id>]`)

Estas são lidas somente do `config.toml` do usuário. Todo campo é opcional, e os tipos embutidos se sobrepõem a padrões fixos. Chaves desconhecidas são rejeitadas.

| Chave | Descrição |
| --- | --- |
| (o id do tipo) | O id de um tipo personalizado começa com letra minúscula e é composto apenas por letras minúsculas, dígitos e `-`, com no máximo 32 caracteres. A palavra reservada `new` não pode ser usada (colidiria com a URL da interface administrativa). |
| `paths` | Os caminhos alvo do tipo personalizado (de 1 a 10 entradas, obrigatório). Não pode ser escrito para tipos embutidos. Somente caracteres alfanuméricos ASCII e `. _ / -`, caminhos relativos e as extensões `md` / `markdown` / `mdx` / `txt` / `rst` / `adoc`. Caminhos dentro de `.git`, os mesmos documentos dos alvos embutidos (como `AGENTS.md`), caminhos que coincidem com padrões sensíveis ou com `exclude`, e duplicatas entre tipos são rejeitados. |
| `guidance` | Para que serve o documento (obrigatório para tipos personalizados, no máximo 1000 caracteres). Não pode ser escrito para tipos embutidos. |
| `create_if_missing` | Se o alvo pode ser criado quando não existe (true para tipos embutidos, false para tipos personalizados). Quando false, o alvo não aparece nem nos caminhos permitidos nem no prompt enquanto não existir. |
| `template` | `"builtin"` / `"none"` / `"templates/<name>.md"`. Veja abaixo. |
| `max_chars` / `max_bytes` | Limites do documento (caracteres e bytes). Se ambos forem informados, ambos valem. Sem a chave, não há limite, inclusive para `agents`. Um `config.toml` novo grava `max_chars = 3000` em `[kinds.agents]` e `[kinds.design]`, e um tipo personalizado criado na interface administrativa também começa em 3000 (as configurações existentes mantêm o que está escrito). `max_chars` / `max_bytes` em `[defaults]` (tela «Geral») aplicam os mesmos limites a todos os documentos, exceto o CHANGELOG, e têm prioridade sobre estes valores por tipo. A tela de edição de um tipo (exceto CHANGELOG) tem campos de máximo de caracteres e de bytes; salvar um campo vazio remove a chave, ou seja, sem limite. |
| `allow_split` | Se o detalhe pode ser movido do documento pai para um diretório de divisão. Padrão: desativado só para `readme`; ativado para `agents`, `design` e tipos personalizados; não para `changelog`. Uma configuração que escreva esta chave não pode ser lida pela 1.0.21 nem por anteriores. |
| `split_dir` | Diretório para onde o detalhe acima dos limites pode ser movido (padrão `docs/<id>`; só para tipos com `allow_split` ativado e `max_chars` / `max_bytes`; não para `changelog`). Até 20 arquivos, um assunto por arquivo. |
| `split_hint_percent` | Percentual de um limite (`max_chars` ou `max_bytes`) a partir do qual, num documento ainda abaixo do limite, sugere-se dividir antes de alcançá-lo (não é uma violação). Valores: 50, 60, 70, 80, 90 e 0 (não sugerir); sem a chave é 80 e qualquer outro valor é erro de configuração. Não afeta tipos sem limite, com `allow_split` desativado nem `changelog`. A tela de edição do tipo na interface de administração (exceto CHANGELOG) tem uma lista suspensa. Uma configuração que escreva esta chave não pode ser lida pela 1.0.22 nem por anteriores. |
| `instructions` | Instruções de edição adicionais (no máximo 2000 caracteres). Junto com `[defaults] instructions` (compartilhado por todos os tipos), em dois níveis, vão apenas para a seção "from user settings" no final do prompt. Elas não podem alterar os caminhos alvo, as regras de segurança nem a forma como commit e push são tratados. |
| `language` | O idioma do documento (`ja` / `en-US`, etc.). Quando omitido, segue-se o idioma do documento existente. É o idioma dos documentos gerados e é separado do idioma das telas e da saída (os prompts do worker são em inglês, mas o comportamento de `language` não muda). Definir `language` em `[defaults]` (lista suspensa da tela «Geral») aplica um único idioma a todos os documentos e tem prioridade sobre este valor por tipo; o valor por tipo pode ser escolhido na tela de cada tipo e nos «Detalhes» da lista de tipos. |
| `required_headings` | Títulos cuja presença é verificada após a manutenção (no máximo 20). |
| `timing` | Quando executar. Veja abaixo. |
| `changelog` | Configurações do CHANGELOG (somente para o tipo `changelog`). Veja abaixo. |

Se, em um tipo com `allow_split` desativado, já existirem arquivos divididos (o `split_dir` indicado ou, se não houver, os `*.md` rastreados diretamente em `docs/<id>`), a próxima manutenção os integra ao documento pai e os apaga. AGENTS também é integrado, mesmo que o resultado seja grande. O README não é mais dividido por padrão; um README já dividido em `docs/readme` é integrado na próxima manutenção. Para continuar dividindo, escreva `allow_split = true` em `[kinds.readme]`. A tela de edição de um tipo na interface administrativa tem a caixa "Permitir divisão", e `docs list --json` / `docs show --json` mostram `allowSplit`.

Os **templates** só podem ser especificados como `templates/<name>.md` dentro da pasta de configurações (arquivos dentro do repositório e caminhos absolutos arbitrários não são permitidos; para o CHANGELOG, `builtin` é o template Keep a Changelog embutido). Em tempo de execução, verifica-se que o arquivo é um arquivo regular (não um link), com no máximo 16 KiB, em UTF-8, sem caracteres de controle além de quebra de linha e tabulação, sem `<<<` e fora do repositório; se qualquer verificação falhar, o worker não é iniciado, a posição processada não avança e a execução é ignorada (ela é processada na próxima vez, depois que você corrigir o arquivo). Um template é usado como estrutura ao criar um novo documento; para documentos existentes, a estrutura existente tem precedência.

### Verificações pós-manutenção

Os limites (`max_chars` / `max_bytes`), `required_headings` e a imutabilidade das entradas publicadas do CHANGELOG são verificados pelo Rust independentemente do modo de permissão do worker (`restricted` / `bypass`). Se os limites ou os títulos obrigatórios continuarem violados, o worker é executado de novo até duas vezes no mesmo hook para corrigir apenas essas violações; se persistirem, o resultado recebe commit e push com um aviso (exibido na mensagem do hook, em `warnings` de `run-now --json` e no histórico). Se entradas publicadas do CHANGELOG forem alteradas, a saída do worker é descartada e a manutenção termina sem commit.

### Timing (`[kinds.<id>.timing]`)

| Chave | Descrição |
| --- | --- |
| `when` | `push` (padrão; a cada push) / `release` (quando aparece uma tag de release) / `manual` (somente em `run-now`) |
| `paths` | Uma lista de globs. O tipo só é alvo quando um dos caminhos alterados neste intervalo de push coincide (sem condição quando omitido) |
| `min_interval_hours` | Intervalo mínimo desde a última conclusão (de 0 a 720 horas) |

Tipos CHANGELOG e personalizados cujo alvo não existe e não pode ser criado ficam fora da decisão e, quando não há documento a processar, o worker não é iniciado e apenas a posição processada avança (`kind_runs` também não é registrado). Quando a manutenção é retomada após uma falha do worker ou similar, ela recomeça apenas com os tipos que estavam pendentes primeiro (registrados no estado).

Todas as condições são avaliadas como AND. `release` se aplica quando uma tag que coincide com `release_tag` (`v*` para tipos diferentes de CHANGELOG) é alcançável a partir da posição enviada e a seção dessa tag ainda não existe em `CHANGELOG.md` (tipos diferentes de CHANGELOG usam o mesmo critério, então, se o seu procedimento de release escreve a seção da versão antes de criar a tag, `release` nunca dispara para esses tipos). Somente os tipos pendentes são processados juntos em uma única execução do worker e, se nenhum tipo estiver pendente, o worker não é iniciado e apenas a posição processada avança. O horário da última conclusão é mantido por tipo na tabela `kind_runs` do banco de estado e os repositórios em espera na tabela `poll_queue` (a versão do banco de estado não muda).

A avaliação acontece somente quando um novo push é detectado e em `run-now`. O intervalo mínimo, portanto, significa "executar no **próximo push** depois que o intervalo passou"; ele não dispara apenas porque o tempo passou. As alterações de um push que veio cedo demais não são levadas para a execução seguinte, mas o worker examina toda a diferença do intervalo de push ao atualizar os documentos. `run-now` ignora o timing e processa todos os tipos habilitados.

### Manutenção do CHANGELOG (`[kinds.changelog.changelog]`)

- Ele segue o formato existente (o template embutido Keep a Changelog é usado apenas ao criar o arquivo). Cada push atualiza somente a seção `Unreleased`, e o worker não pode alterar seções já lançadas. O Rust compara antes e depois da manutenção e, se mesmo um byte de uma seção lançada mudou, uma seção desapareceu ou foi reordenada, ou definições de referência de link foram perdidas, isso é tratado como violação das verificações acima (nenhum commit é feito).
- Para o histórico, o Rust reúne tudo desde o commit que alterou o `CHANGELOG.md` pela última vez até este push e passa ao prompt como **dados não confiáveis** (assuntos dos commits, caminhos alterados e tags do intervalo, até 48 KiB no total). Isso porque um worker restrito não consegue executar `git log`. Os commits de manutenção do próprio Scriptura são excluídos.
- `on_release = "promote"` (padrão): se ainda não houver seção para a versão correspondente a uma tag do intervalo, o conteúdo de `Unreleased` é movido para a seção dessa versão. Se a seção já existir, nada acontece (o resultado é o mesmo mesmo que o procedimento de release a tenha escrito primeiro). `ignore` não cria seções de versão.
- `backfill = "tags"` (padrão): quando o `CHANGELOG.md` não existe, ele cria seções por versão voltando pelas tags alcançáveis, das mais novas para as mais antigas, até `backfill_max_releases` (1 a 50, padrão 20) tags e até `backfill_max_commits` (1 a 1000, padrão 300) commits no total entre tags adjacentes. `none` não volta no histórico. `format` (`existing` / `keep-a-changelog`) e `release_tag` (padrão `v*`) também podem ser especificados.
- O nome do arquivo é resolvido a partir da sua grafia no Git sem diferenciar maiúsculas de minúsculas (`Changelog.md` e similares também são alvos). Quando a grafia não pode ser fixada em uma só, ou o conteúdo anterior à edição não pode ser lido do Git, o caso é tratado como não verificável e conta como violação. Se o `CHANGELOG.md` for ignorado pelo Git, a nova manutenção é pulada sem iniciar o worker.
- A correspondência de versões com tags também trata o nome da versão sem o prefixo fixo de `release_tag` (o `v` de `v*`, o `release-` de `release-*`, e assim por diante) como correspondência (`## [1.2.0]`). Títulos como `## Version 1.2.0`, `## 2026-01-01 (v1.2.0)` e `## [v1.2.0]` também correspondem à tag `1.2.0`. O título da primeira linha de um documento que começa com BOM também é reconhecido. Os motivos de violação não imprimem o texto do título e são dados por número, como "a n-ésima seção de versão". Para as definições de referência de link das seções lançadas, também se verifica que o conteúdo e a ordem sejam preservados e que rótulos existentes não sejam redefinidos.
- Limitações: um push apenas de tags (`git push --tags`) não pode ser detectado. Ele é capturado pelo próximo push de branch ou com `--follow-tags`. Ao manter o `CHANGELOG.md`, um procedimento de release que atualize o mesmo arquivo pode entrar em conflito (o `doctor` aponta isso).
- **Sem CHANGELOG.md em sites** (`skip_sites`, ativado quando a chave está ausente, e `sites`): o Scriptura não detecta sites. Marque o repositório como site na página de detalhes dele na interface administrativa (a marca também é removida ali) ou escreva a raiz dele em `sites` (caminhos absolutos, no máximo 64; uma pasta acima de uma pasta monitorada é inválida; a própria pasta monitorada é aceita). Não há comando de CLI. Uma edição manual passa a valer na manutenção seguinte, sem nenhuma confirmação. Só tem efeito quando o tipo `changelog` está habilitado, `skip_sites` está ativado e o repositório está marcado e dentro do alcance monitorado (não um submódulo). Nesse caso nenhum CHANGELOG é criado nem complementado, e o `CHANGELOG.md` rastreado da raiz é apagado no commit e push normais da manutenção; se for rastreado e tiver alterações sem commit ou em staged, ou se não for rastreado nem ignorado, ele é mantido e você é avisado a cada push; um arquivo ignorado é mantido. Se a manutenção falhar, ele é restaurado a partir do HEAD, às vezes só na manutenção seguinte. Arquivos como `packages/*/CHANGELOG.md` não são tocados. A execução que o apaga também processa AGENTS, README e DESIGN habilitados (exceto os com `when = manual`) independentemente do timing, sem as regras que exigem um link ou registro no CHANGELOG. Uma configuração que escreva `skip_sites` ou `sites` não pode ser lida pela 1.2.5 nem por anteriores.

### Exemplo de configuração (schema 4)

```toml
schema = 4

[watch]
folders = ["D:/Dev"]

[defaults]
documents = ["AGENTS.md", "DESIGN.md", "README.md", "CHANGELOG.md", "architecture"]
instructions = "Write in a plain, declarative style and never speculate"      # additional instructions shared by all kinds

[kinds.agents]
max_bytes = 20000

[kinds.changelog]
max_chars = 40000
instructions = "Record only user-visible changes"
[kinds.changelog.timing]
when = "push"
[kinds.changelog.changelog]
on_release = "promote"
backfill = "tags"

[kinds.architecture]                              # a custom kind
guidance = "Describe the system structure, responsibilities, and data flow"
paths = ["docs/ARCHITECTURE.md"]
create_if_missing = false
template = "templates/architecture.md"            # under the settings folder
max_chars = 15000
required_headings = ["Overview"]
[kinds.architecture.timing]
paths = ["src/**", "Cargo.toml"]
min_interval_hours = 24
```

## Gravação das configurações e histórico de alterações

Todas as gravações de configurações, seja pela CLI ou pela interface administrativa, passam pelo mesmo caminho (`src/ops.rs` e `config::update_in`). Os escritores são serializados com `config-lock.sqlite3` na pasta de estado, e a interface administrativa compara a versão que exibiu (o SHA-256 do arquivo, ou `missing` se o arquivo não existir) e, se o arquivo foi alterado em outro lugar, não salva e pede que você recarregue (a CLI não compara versões). Imediatamente antes de salvar, o conteúdo anterior é guardado em `config-history/` na pasta de estado (50 entradas são mantidas), e o salvamento é atômico. Uma configuração quebrada não é reescrita. Uma operação que não altera nada não salva nem guarda nada. Em "Histórico de alterações de configuração" na interface administrativa você pode inspecionar diferenças e restaurar; o conteúdo anterior a uma restauração também é mantido no histórico. Quando uma restauração ampliaria o alcance do monitoramento (adicionar uma pasta, remover uma exclusão, adicionar um branch), o momento é gravado antes de salvar, para que os pushes anteriores à ampliação não sejam processados depois.

## Interface administrativa (`scriptura ui`)

```powershell
scriptura ui [--port <n>] [--no-open] [--tray]
scriptura ui --autostart on|off
```

Uma tela no navegador para lidar com repositórios, histórico, configurações (incluindo documentos) e diagnósticos. Está disponível em 9 idiomas (ja, en, zh-CN, zh-TW, ko, es, fr, de, pt-BR). O idioma é escolhido nesta ordem: o seletor de idioma no rodapé (salvo em um cookie) → o `Accept-Language` do navegador → inglês. Por padrão ela não é residente: o comando que a iniciou termina quando você escolhe "Quit" na tela, pressiona Ctrl+C, ou após 60 minutos de inatividade (adicione `--tray` para mantê-la residente; veja abaixo). Os hooks não verificam se a tela está aberta. Ela é controlada pela feature do cargo `ui` (habilitada por padrão) e não é incluída quando o build é feito com `--no-default-features` (`scriptura ui` então se recusa e encerra).

- **Escuta**: somente em `127.0.0.1` (a porta padrão é 7468; `--port 0` escolhe uma porta livre). Se a porta estiver em uso, ele encerra.
- **Modo residente (`--tray`)**: permanece residente com um ícone na bandeja do sistema no Windows e na barra de menus no macOS (o Linux não é suportado; `--tray` se recusa e encerra). Clicar no ícone abre a interface administrativa, e o menu do botão direito oferece "Abrir a tela de gerenciamento", "Verificar atualizações" (somente na edição Setup; abre o painel "Atualizações do aplicativo" em "Aplicativo e atualizações" e começa a verificar automaticamente) e "Sair". Enquanto está residente, ela não encerra por inatividade. A sessão também não expira (abas deixadas abertas continuam conectadas), e uma nova chave descartável é emitida toda vez que você abre a tela pelo ícone (uma chave reemitida expira em 5 minutos, e uma chave anterior não utilizada se torna inválida). Com uma porta diferente de 0, o login é mantido ao reiniciar o aplicativo, o PC ou o navegador, e as abas fixadas continuam conectadas (o cookie `scriptura_resident_<port>`, com `HttpOnly; SameSite=Strict; Path=/`, válido por 400 dias e renovado sempre que uma tela é aberta, é comparado com os SHA-256 de até 16 sessões guardados em `ui-sessions-<port>.json` na pasta de estado). "Sair" não encerra o login. Para invalidar todos os logins, saia e exclua esse arquivo (no servidor, um login nunca expira; ele vale até ser substituído pelo 17º ou até o arquivo ser excluído; excluir durante a execução não tem efeito). No Windows, executar `scriptura ui --tray` novamente enquanto já há uma instância residente na porta padrão não inicia uma segunda; a instância residente abre o navegador. Quando é iniciada a partir de algo que não seja um terminal (como o menu Iniciar), ela se reinicia como um processo sem janela de console.
- **Residente no logon (somente edição Setup; ativado por padrão)**: permanece ativado, a menos que você o desative com `scriptura ui --autostart off` ou com a caixa de seleção de "Aplicativo e atualizações" (`tray_autostart` em `app-update.json` na pasta de estado; um valor desativado salvo antes é mantido, e um valor ausente ou ilegível conta como ativado). Nenhuma entrada de logon adicional é criada; a interface residente é iniciada depois que o `update-apply` do logon termina (se ela iniciasse antes, a pasta de instalação seria considerada como tendo outro processo em execução e as atualizações nunca seriam aplicadas). Em um logon em que uma atualização é aplicada, o atualizador inicia a interface residente da nova versão após a troca. A entrada do menu Iniciar da edição Setup (uma inicialização sem argumentos) mostra suas orientações e depois mantém a interface administrativa residente e a abre no navegador. Como o Scriptura continua em execução a partir da pasta de instalação enquanto está residente, uma atualização baixada é aplicada no próximo logon ou imediatamente com "Instalar a atualização" no painel (abaixo). `--autostart` não pode ser usado com o executável incluído no plugin nem com o do `install` standalone (mantê-la residente com `ui --tray` continua funcionando).
- **Painel "Atualizações do aplicativo" (somente edição Setup)**: o painel "Atualizações do aplicativo" de "Aplicativo e atualizações" (`/settings/app#updates`) mostra a versão atual e tem caixas de seleção para a atualização automática e para a residência no logon, um botão "Verificar atualizações" e um botão "Instalar a atualização" (exibido quando há uma versão nova). A verificação ignora o intervalo de 24 horas e não baixa nada. A instalação baixa, verifica o signatário e, se nenhum outro processo do Scriptura (hook, worker ou outra interface administrativa) estiver em execução a partir da pasta de instalação e não houver um run-now em andamento, pede ao atualizador que a aplique e encerra a interface administrativa (caso contrário, não faz nada e pede para tentar novamente mais tarde; nenhum processo é encerrado à força). Se a interface for residente, o atualizador inicia a nova versão e a aba aberta entra novamente por conta própria quando a reinicialização termina (se isso não acontecer, abra a tela de administração novamente pelo ícone da bandeja (barra de menus)). Uma interface iniciada a partir de um terminal apenas é encerrada. "Verificar atualizações" no menu da bandeja abre `/settings/app?check_updates=1#updates` e começa a verificar automaticamente. Sem JavaScript, os mesmos botões funcionam e o resultado é exibido em outra tela. Em outras edições, o painel apenas informa que está disponível na edição Setup.
- **Proteção**: a URL com chave descartável gerada a cada inicialização (`/auth?key=…`) é trocada uma única vez por um cookie de sessão (`HttpOnly; SameSite=Strict`) (sem o cookie, a resposta é 401). O Host deve ser apenas `127.0.0.1:<port>` ou `localhost:<port>`; se houver um Origin, ele deve ser da mesma origem; e um POST exige mesma origem (`Origin` ou `Sec-Fetch-Site`) mais um token CSRF. Cabeçalhos de resposta como CSP, `nosniff` e `no-store` são adicionados, e valores secretos nunca são exibidos. Como os navegadores não isolam cookies por porta, o cookie também é enviado a serviços em execução em outras portas 127.0.0.1 do mesmo PC (processos do mesmo usuário já podem acessar o arquivo de configurações, então a única preocupação é um serviço local com privilégios diferentes).
- **Conflitos**: um salvamento compara a versão que foi exibida e, se o arquivo foi alterado em outro lugar, pede que você recarregue.
- **Tela de confirmação**: as operações que ampliam o alcance do monitoramento (adicionar uma pasta, remover uma exclusão, adicionar um branch; os documentos dos repositórios dentro delas passam por commit e push automáticos), mudar a permissão para `bypass`, adicionar o caminho alvo de um tipo personalizado e `run-now` (e restaurar o histórico para uma versão que inclua algum desses itens) não gravam no primeiro envio; mostram uma lista das alterações e pedem uma confirmação de uso único (válida por 10 minutos). O mesmo vale para marcar um site quando isso apaga um arquivo, mudar `skip_sites` de desativado para ativado, salvar o tipo CHANGELOG de volta entre os documentos mantidos e restaurar um histórico que acrescenta `sites` ou reativa CHANGELOG ou `skip_sites`.
- **Telas**: uma barra lateral esquerda mostra sempre todos os destinos (o seletor de idioma e «Sair» ficam no fim da barra). [Ver] Início (avisos, próximos passos, manutenção e processos em execução ou em espera em tempo real, manutenções recentes, estado dos repositórios; convida a adicionar uma pasta enquanto não houver nenhuma) / Repositórios (lista e estado dos repositórios conhecidos no banco de estado; a página de detalhes (`/repos/view?root=…`) põe as ações (`run-now`, pausar = adicionar às exclusões / retomar = remover a exclusão) no título e recolhe as informações internas; as antigas telas de registro, habilitação e remoção foram removidas, e envios de telas antigas não gravam nada e pedem que você recarregue) / Histórico de manutenção (resultados, commits, motivos). [Configurações] Escopo monitorado (`/watch`; edição das pastas monitoradas, das exclusões, dos branches alvo e dos sites) / Documentos (um formulário para as configurações comuns a todos os documentos: documentos alvo, idioma, limites, instruções compartilhadas e exclusões; em uma segunda aba (`?tab=common` / `?tab=kinds`), adicionar, editar e excluir tipos de documento e editar templates em `templates/`; as configurações detalhadas de cada linha mostram o valor realmente aplicado, e um valor igual ao padrão é salvo como não definido) / Execução da manutenção / Aplicativo e atualizações (atualizações, residência no logon, versão, arquivo de configurações; `/settings/app`). [Verificar] Diagnósticos / Histórico de alterações de configuração (histórico de alterações, diferenças, restauração). Cada tela indica em uma linha, logo abaixo do título, o que dá para fazer ali. As antigas telas Geral (`/settings/general`), Document kinds, Update proposals e Consentimento foram removidas (as URLs antigas retornam 404). Na tela "Execução da manutenção", o modelo e o effort são escolhidos em listas, não digitados: a lista de modelos é uma lista integrada e, se a variável de ambiente `ANTHROPIC_API_KEY` já estiver definida, o botão "Atualizar lista de modelos" obtém na memória os modelos mais recentes da API da Anthropic (o Scriptura nunca guarda nem mostra a chave, abrir a tela não faz nenhuma conexão e um valor salvo que não esteja na lista é mantido como "fora da lista"). Os horários são mostrados no fuso horário local do PC que executa a interface (`YYYY-MM-DD HH:MM`); o formato salvo e o JSON da CLI não mudam. `run-now` leva tempo, então roda em segundo plano e você pode acompanhar o status na tela.
- **Histórico de manutenção**: cada execução de manutenção que iniciou o worker, e cada tentativa que falhou antes disso (por um hook ou `run-now`), é registrada no banco de estado (`maintenance_runs`) e exibida em "Histórico de manutenção" (filtro por repositório, 50 por página): origem, tipos, resultado (commit e push feitos / sem alterações / rejeitada / retida / falhou / resultado desconhecido), os documentos com as linhas adicionadas e removidas, o intervalo e o commit resultante, e o motivo. Conteúdo e diferenças não são armazenados. Até 200 execuções por repositório (as mais recentes) e 2.000 no total são mantidas, e falhas idênticas repetidas aparecem em uma só linha ("×quantidade"). Execuções que nem iniciaram o worker nem falharam (por exemplo, quando nenhum tipo estava pendente) não são registradas.

## Idioma da saída

A saída da CLI, do hook e das orientações do instalador está disponível em 9 idiomas (ja, en, zh-CN, zh-TW, ko, es, fr, de, pt-BR). O idioma é escolhido nesta ordem: `SCRIPTURA_LANGUAGE` → `LC_ALL` → `LC_MESSAGES` → `LANG` → o idioma de exibição do SO → inglês. A interface administrativa usa sua própria ordem de seleção (descrita acima). Chaves e valores JSON destinados a máquinas (como `status`, `outcome` e o `id` do `doctor`) não são traduzidos.

## Comandos

Todos os comandos, exceto `ui`, aceitam `--json` (imprime um único objeto JSON legível por máquina). Sucesso é o código de saída 0, e um erro do usuário ou uma recusa é 1. A saída não contém valores secretos.

| Comando | Descrição |
| --- | --- |
| `watch list` | Mostra as pastas monitoradas, as exclusões e os branches alvo (inclusive os valores efetivos, isto é, main e master quando nenhum é indicado). |
| `watch add --path <folder>` / `watch remove --path <folder>` | Adiciona / remove uma pasta monitorada (caminho absoluto de uma pasta existente; no máximo 64). Adicionar amplia o alcance, então os pushes anteriores não são processados. |
| `watch exclude add --path <folder>` / `watch exclude remove --path <folder>` | Exclui uma pasta e tudo o que há dentro dela / remove a exclusão (remover amplia o alcance). |
| `watch branches set <branch>...` / `watch branches reset` | Define os branches alvo / volta ao padrão (main, master) (adicionar um branch amplia o alcance). |
| `pause [--repo <path>]` / `resume [--repo <path>]` | Adiciona o repositório (o do cwd quando `--repo` é omitido) às exclusões / remove a exclusão. Os comandos removidos `enable` / `disable` (registro de repositórios), as opções `--mode` / `--accept-consent` e os comandos `review` / `apply` / `discard` são recusados com um erro (um patch que sobrou em `<state>/proposals/` ainda pode ser aplicado com `git apply`). |
| `status` | Mostra o estado da instalação, as configurações, o alcance do monitoramento (`watch`: `folders`, `exclude`, `branches`, `effectiveBranches`), as configurações do worker, `legacy` (se o arquivo de configurações ainda está no formato antigo) e as informações da edição Setup (`setup`: se é gerenciada, packId, versão, executável, atualização automática, se a interface administrativa permanece residente no logon (`trayAutostart`), os horários da última verificação / falha, a versão baixada, o resultado do registro e qualquer instalação standalone antiga remanescente). `installedVersion` vem do registro do `install` standalone (`install.json`, ou o `current.json` de uma versão anterior se ausente). `installForm` indica a forma do binário em execução (`setup` = edição Setup, `standalone` = `install` standalone, `other` = incluído no plugin ou build de desenvolvimento), enquanto `installed` só indica se o local do `install` standalone contém um executável. |
| `doctor [--verify]` | Diagnostica o ambiente e as configurações (descrito abaixo). |
| `run-now [--repo <path>] [--documents <id,...>]` | Executa a manutenção uma vez agora, sem esperar por um push (somente para repositórios dentro de uma pasta monitorada, não excluídos e cujo branch atual seja um branch alvo; os demais são recusados com o motivo; o timing é ignorado e todos os tipos habilitados são processados). Os documentos passam por commit e push como em uma execução normal. `--documents` restringe os tipos processados (um tipo não definido, ou desabilitado para este repositório, é recusado sem iniciar o worker). **Observação**: um `run-now` restrito também avança a posição processada, então os tipos fora da restrição não são mantidos para esse push. Em caso de sucesso, `outcome` é `completed`. Em um repositório marcado como site, `--documents changelog` é recusado. |
| `recover --repo <path> [--apply] [--json]` | Serve para sair de um registro de manutenção parado em fail-closed (commit ou push de resultado desconhecido, índice que não pôde ser restaurado, interrupção de causa indeterminada etc.) depois de você mesmo verificar o estado. Sem `--apply`, apenas mostra o registro (fase, erro, commits relacionados, documentos alterados, caminhos que ficaram no índice e se o worker interrompido terminou, o HEAD do registro e o HEAD atual) e não grava nada. `--apply` apenas apaga o registro (marca como complete); não altera a árvore de trabalho, o índice, os commits, as refs, o remote, as configurações nem o cursor, e não executa de novo commit, add nem push. Depois, a manutenção retoma no próximo push ou com `run-now` (o mesmo push é tratado como uma nova manutenção). Um registro parado com HEAD à frente do upstream não deixa a manutenção retomar, mesmo depois de apagado, até que você faça push ou reverta. Não lê as configurações, então também serve para repositórios fora do alcance do monitoramento ou excluídos. É recusado (exit 1) enquanto o worker interrompido ainda estiver em execução, outra manutenção estiver rodando, uma atualização estiver sendo aplicada ou o registro tiver uma fase desconhecida (gravada por uma versão mais nova). Quando `--apply` seria recusado (worker interrompido em execução ou fase desconhecida), a exibição sem `--apply` mostra o motivo e termina com exit 0. Onde não é possível verificar o término do worker (sem `pwsh` / `ps`), passar `--apply` conta como sua confirmação e o registro é apagado; um aviso aparece na exibição. Sem registro, ou com registro concluído, mostra "Não há registro" e termina com exit 0 sem gravar. `--json` emite `ok`, `repo`, `phase`, `error`, `commits` (`kind`, `sha`), `changedPaths`, `indexPaths`, `workerCheck`, `recordHead`, `currentHead` (null se indisponível), `applied` e `message`. Somente CLI: não há botão na interface de administração nem skill do plugin. |
| `docs list [--repo <path>]` / `docs show <id> [--repo <path>]` | Lista os tipos de documento (embutidos e personalizados) e mostra os detalhes de um (habilitado ou desabilitado, caminhos alvo e se existem, limites, timing, estado do template, horário da última conclusão; `show` também imprime a guidance configurada e as instruções adicionais. Somente leitura, e não imprime o conteúdo dos documentos). |
| `ui [--port <n>] [--no-open] [--tray]` / `ui --autostart on\|off` | Inicia a interface administrativa (descrita acima; `--tray` a mantém residente) / alterna a configuração de residência no logon da edição Setup. `--json` não pode ser usado. |
| `connect claude-code [--apply] [--executable <absolute path>]` / `--remove [--apply]` | Registra o hook no settings.json (substituindo hooks antigos do Scriptura hook por hook) / remove apenas o hook do Scriptura. Apenas uma prévia até você passar `--apply`. |
| `update [--check] [--auto on\|off]` | Mostra o estado da atualização automática da edição Setup / verifica e baixa agora (não aplica) / alterna a atualização automática. |
| `update-apply` | Aplica uma atualização baixada somente quando nenhum outro processo do Scriptura está em execução, após verificar o signatário (iniciado automaticamente no logon. O resultado é uma linha JSON cujo `status` é `unmanaged` / `disabled` / `nothingPending` / `busy` / `untrusted` (código de saída 2) / `applied`). |
| `uninstall-setup [--apply]` | Remove o registro da edição Setup (o hook que aponta para si mesma e a aplicação no logon). Apenas uma prévia até você passar `--apply`. |
| `install` / `hook` | Coloca no local de instalação (o caminho avançado tradicional; registrado em `install.json` na pasta de estado) / executa como hook (normalmente não é chamado diretamente). |

## Segurança

- **Opt-in**: enquanto nenhuma pasta monitorada for indicada (`watch add` ou a interface administrativa), nada é executado e nem a pasta de estado é criada. O alcance fica somente no arquivo de configurações do próprio usuário.
- **Commit e push automáticos**: o worker roda na sua árvore de trabalho real, e o Scriptura faz commit e push dos documentos alvo sem perguntar; nada sofre commit se as verificações após a execução abaixo encontrarem um problema. Escolha as pastas monitoradas de modo que contenham somente repositórios nos quais isso seja aceitável, e deixe os demais de fora com `exclude`; o antigo modo propose (propostas de atualização) não existe mais.
- **Padrões sensíveis**: `.env*` / `*.pem` / `*.key` / `*.p12` / `*.pfx` / `id_rsa*` / `id_ed25519*` / `**/secrets/**` / `.git/config` são aplicados como regras de negação de Read / Edit do worker (`--disallowedTools`) quando `restricted`. Você pode acrescentar itens com `exclude`, mas não pode substituí-los para remover algum. Com `bypass` (compatível com o legado; ignora todos os prompts de permissão), essas regras não são aplicadas.
- **Verificações após a execução**: se o worker alterou qualquer coisa além dos documentos alvo (e `.gitignore`), seu resultado não é adotado. Como o worker roda na árvore de trabalho real do usuário, são comparados, em qualquer modo de permissão, os arquivos rastreados e não rastreados da árvore de trabalho antes e depois do worker (alterações em arquivos ignorados como `target/` ficam de fora, porque não dá para distingui-las do trabalho simultâneo do usuário). Se forem encontradas alterações fora dos documentos alvo, com `restricted` elas são tratadas como violação do worker (falha); com `bypass`, como trabalho simultâneo do usuário, e não são tocadas (a árvore de trabalho e o index permanecem como estão e ficam fora do commit); apenas a saída dos documentos recebe commit e push, limitada aos seus caminhos. Se um documento alvo diferir do registro antes da publicação, a saída vai para o stash por possível edição simultânea. Limite: se apenas os documentos alvo forem alterados ao mesmo tempo, não há como distingui-los da saída do worker e eles podem entrar no commit; por isso, não edite os documentos alvo enquanto a manutenção está em execução. Estados incertos de commit e push não são reexecutados e são conciliados pelo banco de estado. Os limites, os títulos obrigatórios e a imutabilidade das entradas publicadas do CHANGELOG são verificados independentemente do modo de permissão (veja acima).
- **Higiene do ambiente**: as configurações de relay originadas da sessão pai (como o aplicativo desktop) são removidas das variáveis de ambiente passadas ao worker.

## Custo e transmissão de dados

O worker de manutenção (Sonnet por padrão) roda com a **sua própria autenticação do Claude**. O conteúdo do repositório que o worker lê é enviado para a Anthropic, e cobranças de uso do Claude (consumo) são geradas a cada execução. O worker roda no máximo uma vez por push, com `worker.timeout_secs` como limite superior.

## Diagnóstico (doctor)

`scriptura doctor [--verify] [--json]` retorna `{id, status, detail}` para cada item (status é `ok` / `warn` / `fail` / `info`). Se houver algum `fail`, o código de saída é 1.

Ele verifica a plataforma suportada, `git`, `claude` (resolução do executável), `claude auth status` (executado no mesmo ambiente do worker, olhando apenas o código de saída e `authMethod`), `gh` (somente quando há um repositório GitHub no alcance do monitoramento), configurações (incluindo `configLegacy` para configurações no formato antigo e `legacyProposals` para patches deixados pelas propostas de atualização removidas), as pastas monitoradas (`watch`; aviso se não houver nenhuma ou se alguma não existir; as raízes de repositório conhecidas no banco de estado também são verificadas), se a pasta de estado é gravável, registros duplicados de hook e `allowManagedHooksOnly` / `disableAllHooks`. Para a edição Setup, ele também informa o registro duplicado entre o plugin e a edição Setup (`setupPlugin`), se o hook da edição Setup existe (`setupHook`), uma instalação standalone antiga remanescente (`legacyInstall`) e o estado da atualização automática (`autoUpdate`) (para uma edição que não seja Setup, apenas um único item `info`, `setup`). O item `kinds` verifica se os templates dos tipos de documento podem ser lidos (local e tamanho) e informa `info` quando um limite é menor que o tamanho atual de um documento existente (a próxima manutenção pode ser rejeitada) e quando há um repositório que mantém o `CHANGELOG.md` (um conflito com o procedimento de release). `--verify` verifica apenas o SHA-256 dos binários listados no `SHA256SUMS` incluído no plugin (`bin/scriptura.exe` e `libexec/scriptura-*`) (launchers, hooks e skills não são cobertos; executáveis fora do plugin também não).

## Locais de estado e armazenamento

| Local | Windows | macOS | Linux |
| --- | --- | --- | --- |
| Local de instalação (o executável fixo `bin\scriptura(.exe)`) | `%LOCALAPPDATA%\Programs\Scriptura` | `~/Library/Application Support/Scriptura/app` | `$XDG_DATA_HOME/scriptura` (padrão `~/.local/share/scriptura`) |
| Estado (banco, locks, publicações,  o histórico de manutenção (no banco), o histórico de alterações das configurações `config-history/`, registro da manutenção em execução `activity/` (removido ao terminar), `ui-handoff.json` para o login automático após instalar uma atualização (apenas o hash da chave; removido na próxima inicialização), `ui-sessions-<port>.json` para manter o login do modo residente (apenas os hashes das sessões; mantido após sair)) | `%LOCALAPPDATA%\Scriptura\state` | `~/Library/Application Support/Scriptura/state` | `$XDG_STATE_HOME/scriptura` (padrão `~/.local/state/scriptura`) |

Definir `SCRIPTURA_HOME` como um caminho absoluto coloca o estado em `<SCRIPTURA_HOME>/state`, o local de instalação em `<SCRIPTURA_HOME>/app` e as configurações em `<SCRIPTURA_HOME>/config.toml`. `SCRIPTURA_DB` também pode mover apenas o banco de estado para outro lugar. Os templates ficam em `templates/` na mesma pasta do arquivo de configurações. Nada é gravado na pasta pessoal do Claude Code (exceto quando `connect claude-code --apply` / `--remove`, o registro automático da edição Setup e `uninstall-setup --apply` reescrevem o `settings.json`). O local de instalação da edição Setup (Windows `%LOCALAPPDATA%\ScripturaApp`) é gerenciado pelo Velopack e substituído nas atualizações, então nenhum estado ou configuração é mantido ali.

## Migração das configurações antigas (registro, consentimento e propose removidos)

- O arquivo de configurações agora é sempre gravado como `schema = 4`. Um arquivo com `schema` de 1 a 3 ou sem essa chave é lido como formato antigo e convertido na leitura; o próximo hook (ou qualquer alteração de configuração) o grava uma vez como schema 4, guarda o conteúdo anterior em `config-history/` e avisa uma única vez quantos registros foram descartados.
- **Os registros de repositórios (`[[repository]]`) e a política de registro (`[enrollment]`) não são migrados.** Depois da atualização não há pastas monitoradas e nada é mantido até que você adicione uma pasta com `scriptura watch add --path <pasta>` ou na interface administrativa. Configurações como `defaults`, `[kinds.*]` e `[worker]` são mantidas.
- As antigas chaves `consent` e `mode` também são descartadas. `status` informa um arquivo que continua no formato antigo como `legacy`, e `doctor` como `configLegacy`.
- A criação automática de um arquivo de configurações com o comportamento anterior (todos os repositórios, modo `push`, permissão bypass) para usuários antigos sem arquivo de configurações foi removida.
- Os patches que sobrarem em `<state>/proposals/` não são lidos nem apagados. Apague-os manualmente se não precisar deles; um patch não aplicado pode ser aplicado com `git apply`. O Scriptura também não limpa mais os clones descartáveis (`work-*`).
- Uma versão anterior do Scriptura que leia um arquivo schema 4 não faz nada; por isso, se você usa o plugin e a edição Setup ao mesmo tempo, atualize os dois.

## Não suportado / não verificado

- Nada foi verificado em hardware real (o desenvolvimento e a verificação são feitos no Windows). A CI em runners hospedados pelo GitHub está configurada para verificar o Linux (x64 / arm64) com um E2E isolado da edição Setup e para compilar, testar, assinar e notarizar o macOS; a aplicação de atualizações no macOS não foi verificada. O macOS Intel está fora de escopo. O código da edição Setup para macOS e Linux (LaunchAgent, autostart XDG, detecção de processos e verificações de assinatura e de local) é uma adaptação da implementação do Remnifold, e nem sequer foi confirmado que compila no Windows (só é verificado na CI).
- No Windows, o valor Run de logon não herda `SCRIPTURA_HOME` (o LaunchAgent do macOS e a entrada de autostart do Linux herdam).
- Uma manutenção interrompida enquanto o worker estava em execução só é retomada depois de confirmar que o worker terminou (no Windows com o PowerShell 7 ou, se faltar, o Windows PowerShell 5.1; nas demais plataformas com `ps`). Só é ignorada quando isso não pode ser confirmado (por exemplo, `ps` ausente ou com falha). O caminho das plataformas que não são Windows não foi verificado em hardware real.
- A publicação via branch + PR está planejada para mais tarde. Os tipos personalizados são limitados a caminhos fixos (globs e varredura de subdiretórios virão depois), e substituições por tipo de modelo e effort, configurações de tipo por pasta monitorada, aplicação forçada de template e edição das configurações pela CLI (`set`) também estão planejadas para mais tarde.
- O modo residente da interface administrativa (`ui --tray`) está disponível somente no Windows e no macOS (o Linux não é suportado). O ícone é um design provisório (desenhado em tempo de execução no Windows, um símbolo do sistema no macOS). No macOS, a inicialização e o encerramento com Ctrl+C foram confirmados em hardware real, mas a aparência do ícone da barra de menus, os cliques e o menu não foram verificados visualmente. Manter-se residente no logon e iniciar a interface residente após a aplicação de uma atualização (edição Setup) não foram verificados em uma instalação real.

## Verificação

```powershell
Set-Location D:\Dev\Scriptura
cargo nextest run --locked --features test-support   # cargo install cargo-nextest --locked
cargo nextest run --locked --features test-support --profile quiescence
cargo build --release
cargo build --release --no-default-features   # a build without the admin UI (the ui feature)
git diff --check
```

A verificação da edição Setup (Velopack) é isolada da seguinte forma, para que nunca toque na instalação real, no `~/.claude/settings.json` nem no valor Run do HKCU.

- Use um packId de teste (por exemplo `ScripturaVelopackTest`; não use `ScripturaApp`) e um `--installto` em uma pasta de trabalho externa.
- Aponte `SCRIPTURA_HOME`, `CLAUDE_CONFIG_DIR` e `TEMP`/`TMP` para a pasta de trabalho por processo (no macOS e no Linux, também `HOME` e `XDG_CONFIG_HOME`).
- Construa o executável com `cargo build --release --features update-feed-test`. Somente builds com essa feature leem `SCRIPTURA_UPDATE_FEED_DIR` (faz da origem de atualização uma pasta local) e `SCRIPTURA_UPDATE_ALLOW_UNSIGNED=1` (permite aplicar pacotes sem assinatura). Nunca a inclua em builds de produção.
- Ao terminar, remova o valor Run de teste (`<test packId> Update`), as informações de desinstalação e o local de instalação.
- Os testes unitários do registro usam um hive dedicado confinado a um arquivo (`RegLoadAppKeyW`), não a chave Run real.

Os testes usam repositórios Git locais isolados e stubs nativos, e não chamam a CLI real do Claude nem qualquer repositório externo. Cada teste cria sua pasta de trabalho dentro da pasta `validation` (ou do local indicado por `SCRIPTURA_TEST_BASE`) e a apaga ao terminar, mesmo que o teste falhe. Para manter as pastas ao investigar uma falha, defina a variável de ambiente `SCRIPTURA_KEEP_TEST_DIRS` com qualquer valor (nada é apagado nem limpo nesse caso). Cada execução também limpa pastas remanescentes (por exemplo após uma execução interrompida, ou as mantidas com `SCRIPTURA_KEEP_TEST_DIRS` depois de passar 1 hora, quando a execução seguinte é feita sem essa variável). Só são limpas as pastas que têm o arquivo de marca `.scriptura-scratch` colocado pelos testes, cujo nome começa com um nome usado pelos testes (por exemplo `maintenance-`), que são diretórios reais (não links nem junções) e cuja última modificação foi há mais de 1 hora; as mais recentes, que podem ser de uma execução simultânea, e as pastas sem marca nunca são tocadas. As pastas de trabalho dos testes `ops` ficam por padrão no `target/tmp` do cargo, e não em `validation`, e seguem as mesmas regras. `compat-golden` é uma pasta de nome fixo que é reutilizada, portanto não cresce. `hook-test-stub` é exclusivo da feature `test-support` e não é implantado.
