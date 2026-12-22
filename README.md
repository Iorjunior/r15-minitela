<div align="center">
  <img src="assets/icon.png" alt="Ícone do R15 Minitela" width="68" height="68" />
  <h1>R15 Minitela</h1>
  <p>
    Alternativa leve e open-source em Rust ao aplicativo oficial da tela auxiliar do
    <strong>Positivo Vision R15</strong> no Windows.
  </p>
  <p>
    <a href="https://github.com/Iorjunior/r15-minitela/releases">Releases</a> •
    <a href="#instalacao-recomendada">Instalação</a> •
    <a href="#recursos">Recursos</a> •
    <a href="#configuracao-e-flags-cli-avancado">CLI &amp; Config</a> •
    <a href="LICENSE">Licença MIT</a>
  </p>
  <br />
  <img src="assets/demo.gif" alt="R15 Minitela funcionando ao vivo na tela auxiliar do Positivo Vision R15" width="260" />
  &nbsp;&nbsp;
  <img src="assets/preview.png" alt="Prévia digital do layout de métricas 240x240 do R15 Minitela" width="240" height="240" />
</div>

---

O **R15 Minitela** roda discretamente na bandeja do sistema (*System Tray*) do Windows e exibe métricas em tempo real (`CPU`, `RAM`, `NET` e `DISK`) diretamente na minitela auxiliar de 240×240 px do notebook **Positivo Vision R15**, sem janelas abertas, sem bloatware e com sincronização imediata de energia com a tela principal.

---

## Recursos

- **Layout minimalista de métricas em fundo preto puro:** exibe `CPU`, `RAM`, `NET` (taxa de rede em escala logarítmica) e `DISK` com barras nativas desenhadas pelo hardware da telinha e leitura em tempo real.
- **Configuração automática na primeira execução:** ao conectar, o programa lê o registrador `2005` para verificar a assinatura do layout (`0x50534D02`), sem desgaste desnecessário da memória Flash. Se a telinha ainda estiver com o layout de fábrica, o layout embutido (~144 KB) é gravado automaticamente em poucos segundos e as métricas começam logo em seguida.
- **100% discreto na bandeja do sistema (System Tray):** funciona sem nenhuma janela visível, com executável compacto (~460 KB) e consumo mínimo de memória RAM e CPU.
- **Sincronização instantânea de energia:** reduz o brilho automaticamente quando a tela principal escurece (`20%` por padrão) e apaga a minitela (`0%`) imediatamente quando o monitor do notebook desliga ou o sistema entra em suspensão, restaurando a tela e o brilho ao religar.
- **Tecla dedicada `MiniTela` (`F16`):** mapeia a tecla física exclusiva do Positivo Vision R15 via `RegisterHotKey` (sem hooks invasivos) para **desligar/ligar** a telinha instantaneamente, restaurando o último nível de brilho escolhido.
- **Menu completo na bandeja do sistema:**
  - `Status: ...` — exibe o estado da conexão, porta COM e resumo das métricas atuais (item informativo).
  - `Brilho` — submenu rápido com `100%`, `75%`, `50%`, `25%` e `Desligar (0%)` (salvo automaticamente em `config.ini`).
  - `Iniciar com o Windows` — ativa ou desativa a inicialização automática para o usuário atual (`HKCU`).
  - `Reinstalar layout na telinha` — regrava manualmente o layout embutido (`Texture.acf`) quando necessário.
  - `Abrir pasta de logs` — abre `%LOCALAPPDATA%\r15-minitela` diretamente no Windows Explorer.
  - `Sair` — encerra o processo de forma limpa e remove o ícone da bandeja.

---

<a id="instalacao-recomendada"></a>
## Instalação (Recomendada)

1. Acesse a página de [Releases](https://github.com/Iorjunior/r15-minitela/releases) e baixe o instalador `r15-minitela-vX.Y.Z-setup.exe`.
2. Execute o instalador:
   - A instalação é feita por usuário em `%LOCALAPPDATA%\r15-minitela` e **não exige privilégios de administrador**.
   - Configura opcionalmente (marcado por padrão) o início automático com o Windows.
   - Cria atalho no Menu Iniciar e registro padrão para remoção em *Aplicativos Instalados* do Windows.
3. **Nota sobre o Windows SmartScreen:** por ser um projeto open-source independente sem certificado comercial pago de assinatura de código, o Windows Defender SmartScreen pode exibir o aviso *"O Windows protegeu o computador"*. Para prosseguir, clique em **Mais informações → Executar assim mesmo**. Caso prefira validar o arquivo antes de executar, confira os hashes em `SHA256SUMS.txt` disponíveis em cada release ou compile diretamente do código-fonte.
4. **Versão portátil:** se preferir não usar o instalador, baixe `r15-minitela-vX.Y.Z-windows-x64-portable.zip`, extraia para uma pasta de sua preferência e execute `r15-minitela.exe`.

> Na primeira vez que a minitela for detectada, aguarde alguns segundos até a notificação confirmar a configuração automática do layout. Nas execuções seguintes, a inicialização é instantânea.

---

## Como funciona (Resumo Técnico)

- **Comunicação USB CDC:** conversa diretamente com o microcontrolador `GC9002` da minitela via porta serial virtual (`VID:PID 0324:0324`, `115200 8N1`), usando protocolo binário próprio com framing `AH ... MI`.
- **Verificação inteligente da Flash:** antes de gravar qualquer dado, consulta o registrador `2005` comparando com a assinatura `0x50534D02`. A gravação na partição de textura da Flash SPI (`0x08100000`) só ocorre quando a assinatura está ausente/desatualizada ou quando solicitada manualmente, preservando a vida útil da memória Flash.
- **Coleta nativa e eventos de energia:** utiliza exclusivamente APIs Win32 nativas (`GetSystemTimes`, `GlobalMemoryStatusEx`, `GetIfTable2`, `GetDiskFreeSpaceExW`) e recebe eventos instantâneos de estado do monitor via `GUID_CONSOLE_DISPLAY_STATE` (`RegisterPowerSettingNotification`).

---

<a id="configuracao-e-flags-cli-avancado"></a>
## Configuração e Flags CLI (Avançado)

As preferências alteradas pelo menu da bandeja (como o nível de brilho) são salvas em:

- **Arquivo de configuração:** `%LOCALAPPDATA%\r15-minitela\config.ini`
- **Logs rotacionados:** `%LOCALAPPDATA%\r15-minitela\daemon.log` (rotação automática ao atingir 256 KB, mantendo backup `.old`)

Exemplo de `config.ini`:

```ini
port=auto
interval_ms=1500
brightness=100
dim_brightness=20
disk=C:\
```

Os argumentos de linha de comando têm precedência sobre os valores carregados do `config.ini`:

| Flag | Argumento | Padrão | Descrição |
| :--- | :--- | :--- | :--- |
| `--port` | `<auto\|COMx>` | `auto` | Seleciona a porta serial automaticamente (priorizando `VID:PID 0324:0324`) ou força uma porta específica (ex.: `COM3`). |
| `--interval-ms` | `<u64>` | `1500` | Intervalo de atualização das métricas em milissegundos (mínimo: `250`). |
| `--brightness` | `<0..100>` | `100` | Brilho normal da minitela em porcentagem (`0` a `100`). |
| `--dim-brightness` | `<0..100>` | `20` | Brilho aplicado automaticamente quando a tela principal escurece (`0` a `100`). |
| `--disk` | `<path>` | `C:\` | Caminho/unidade monitorada na barra e indicador `DISK`. |
| `--log-file` | `<path>` | `%LOCALAPPDATA%\r15-minitela\daemon.log` | Caminho customizado para o arquivo de log rotacionado. |
| `--console` | — | `false` | Também envia os logs para `stdout`/`stderr` no terminal. |
| `--once` | — | `false` | Conecta à minitela, envia um único quadro de métricas e encerra. |
| `--no-auto-flash` | — | `false` | Ignora a verificação automática de assinatura e não grava o layout automaticamente. |
| `--flash-layout` | — | `false` | Força a gravação do `Texture.acf` embutido na minitela, aguarda o reinício e encerra. |
| `-h`, `--help` | — | — | Exibe a mensagem de ajuda e encerra. |

---

## Compilar do código-fonte

### Pré-requisitos

- **Rust** (toolchain `stable-x86_64-pc-windows-msvc`)
- **Inno Setup 6** (`iscc`), opcional — apenas caso queira gerar o instalador `.exe`

### Comandos

```powershell
# Executar a suíte de testes unitários
cargo test

# Compilar o binário otimizado de produção (target\release\r15-minitela.exe)
cargo build --release

# (Opcional) Gerar o instalador Windows com o Inno Setup 6
iscc /DMyAppVersion=0.1.0 installer\r15-minitela.iss
```

### Scripts auxiliares (Assets & Layout)

O binário já inclui o layout compilado em `assets/Texture.acf`, portanto não é necessário recompilá-lo para compilar o projeto em Rust. Caso queira modificar ou reconstruir os assets:

- [scripts/build_metrics_layout.py](scripts/build_metrics_layout.py): gera a prévia `assets/preview.png` e recompila o layout `assets/Texture.acf` de 1 página em sala limpa usando o compilador GC9002 (informado via `--compiler-dir` ou variável de ambiente `MINITELA_COMPILER_DIR`).

---

## Aviso de Segurança & Isenção

- Este é um **projeto independente mantido pela comunidade**, sem qualquer vínculo, endosso ou afiliação oficial com a **Positivo Tecnologia**.
- As operações de gravação de layout atingem **exclusivamente a partição de textura (`0x08100000`)** da memória Flash do módulo auxiliar. O aplicativo **nunca altera o bootloader (`0x08000000`)** nem o firmware principal do MCU `GC9002`.
- O software é fornecido "como está" (*as-is*), nos termos da licença MIT, sendo o uso por conta e risco do usuário.

---

## Licença e Créditos

- Distribuído sob a licença **[MIT](LICENSE)**.
- Consulte [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) para as atribuições completas de terceiros, incluindo a fonte **Inconsolata** (SIL Open Font License 1.1) rasterizada no atlas de `assets/Texture.acf`, as crates Rust utilizadas e o empacotador Inno Setup.
- Agradecimento especial à comunidade responsável pela engenharia reversa inicial do protocolo serial e do formato de layout da minitela do Positivo Vision R15.
