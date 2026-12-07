# Tasks

## 1. Certificado do dono

- [x] 1.1 Gerar certificado autoassinado de assinatura de código (RSA 3072, EKU codeSigning, 5 anos, `CN=guilhermexp`) em `~/.config/clovy/release-signing/` com PFX, `.cer` e senha (modo 700/600); `openssl pkcs12 -info -nokeys` confirma o EKU e a validade
- [x] 1.2 Cadastrar `WINDOWS_CERTIFICATE` (PFX em base64) e `WINDOWS_CERTIFICATE_PASSWORD` em `guivarelaxp/os-clovy`; `gh secret list` mostra os dois

## 2. Confiança no runner efêmero

- [x] 2.1 Criar `src/test/windows-release-certificate.test.mjs` exigindo, no script de preparação, a confiança em `LocalMachine\Root` e `LocalMachine\TrustedPublisher` condicionada a `Subject -eq Issuer`, depois da checagem de runner efêmero; ver falhar (RED)
- [x] 2.2 Implementar no `scripts/prepare-windows-release-certificate.ps1`; teste passa (GREEN) e o script continua recusando execução fora do runner hospedado
- [x] 2.3 Atualizar `docs/release-windows.md` com o certificado próprio e a importação do `.cer` no Windows do dono
- [x] 2.4 Build Windows: `powershell.exe` iniciado a partir do PowerShell 7 herdava o `PSModulePath` e carregava o `Microsoft.PowerShell.Archive` do 7 (`Expand-Archive` falhou com "Cannot find an overload for ExtractToDirectory" no run 46811246017). `prepare-agent-browser`, `prepare-agent-desktop` e `prepare-windows-mcp` removem a variável ao iniciar `powershell.exe` (função embutida em cada um, para os digests de proveniência já rastreados cobrirem a mudança); `src/test/windows-powershell-env.test.mjs` falhou antes (RED) e passa (GREEN)
- [x] 2.5 Build Windows: `src-tauri/src/computer_use_owned_runtime.rs` tem digest fixado em `agent-desktop-pin.json`, mas não tinha `eol=lf`; o checkout CRLF do runner deu "Owned browser runtime source digest mismatch" (run 46814129167). Regra adicionada ao `.gitattributes`; `src/test/pinned-digest-line-endings.test.mjs` confere `git check-attr eol` dos quatro arquivos com digest fixado (RED → GREEN)
- [x] 2.6 Build Windows: o upstream do agent-desktop não tem `.gitattributes`, e o `git archive` aplicava o `core.autocrlf=true` global do runner, gerando `Cargo.lock` com CRLF ("Archived lock differs from pinned source", run 46816608186). `prepare-agent-desktop.mjs` arquiva com `-c core.autocrlf=false`; teste em `pinned-digest-line-endings.test.mjs` (RED → GREEN); comportamento do `git archive` reproduzido localmente (CRLF com `true`, LF com `false`)
- [x] 2.7 Build Windows: o `signCommand` do Tauri (`powershell.exe windows-sign.ps1`) herdava o `PSModulePath` do PowerShell 7 e falhou com "failed to run powershell.exe" ao assinar `clovy.exe` (run 46818888385), enquanto as assinaturas com ambiente filtrado passaram. `build-windows.ps1` remove a variável só durante o build do Tauri e a restaura no `finally`; teste em `windows-powershell-env.test.mjs` (RED → GREEN)
- [x] 2.8 Build Windows: a verificação final do relay MCP falhou com "MCP relay bytes/provenance do not match…" sem dizer o campo (run 46829259797); o binário empacotado é igual ao preparado e nenhum script conhecido altera as fontes do digest. `prepare-windows-mcp.mjs` passa a gravar o digest de cada arquivo de fonte no manifesto e o erro lista os campos e arquivos divergentes; `src/test/windows-mcp-relay-manifest.test.mjs` (RED → GREEN). O diagnóstico do run 46837657365 apontou `sourceSha256 (changed: src-tauri/Cargo.toml)`: o checkout do Windows gera o manifesto com CRLF e o Tauri CLI o reescreve em LF no início do build (reproduzido localmente: `Cargo.toml` convertido para CRLF volta a LF em ~2 s de `tauri build`, idêntico ao original). Regra `src-tauri/Cargo.toml text eol=lf` no `.gitattributes`; teste em `pinned-digest-line-endings.test.mjs` (RED → GREEN)
- [x] 2.9 Build Windows: o Chrome for Testing vem sem assinatura e o bundler do Tauri assina no lugar os `.exe`/`.dll` sem assinatura dos recursos (15 arquivos em `resources/agent-browser/win64/chrome/`), alterando os bytes depois do inventário do preparo ("Pinned browser resources are missing or modified for win64", run 46850430253); o `clovy-agent-browser.exe`, já assinado no preparo, foi pulado. Como o `signMac` no macOS, o preparo no Windows assina e verifica todo `.exe`/`.dll` do stage antes do inventário (`windowsSigningTargets` em `scripts/agent-browser/windows-signing.mjs`), preservando arquivos do Chrome que já tenham assinatura válida do fornecedor; `docs/release-windows.md` atualizado; `src/test/agent-browser-windows-signing.test.mjs` (RED → GREEN)

## 3. Release com Windows

- [x] 3.1 Commit de entrega com gate `review-pair.sh --staged --gate` e `--verify-receipt`; push
  > `036a74fe` + `80a1e0a5` + `1c36f684`, gate exit 0 (OpenQodex + fallback; `ocr` falhou por configuração), recibo `.tmp/verify/windows-certificado-proprio/review-pair/1/`.
- [x] 3.2 `CLOVY_RELEASE_PLATFORMS=all`; release com Mac e Windows conclui no workflow `release`
  > v0.1.11 (run 46811246017) não publicou: passo do certificado passou; Windows falhou na extração do Chrome (tarefa 2.4); macOS cancelado por falta de runner arm64. Segue como v0.1.12.
  > v0.1.12 (run 46814129167) não publicou: extração do Chrome passou; Windows falhou no digest do runtime (tarefa 2.5); macOS de novo sem runner. Segue como v0.1.13.
  > v0.1.13 (run 46816608186) não publicou: digest do runtime passou; Windows falhou no lock arquivado do agent-desktop (tarefa 2.6); macOS sem runner. Segue como v0.1.14.
  > v0.1.14 (run 46818888385) não publicou: macOS passou; Windows compilou e assinou os auxiliares, mas falhou na assinatura do `clovy.exe` pelo Tauri (tarefa 2.7). Segue como v0.1.15.
  > v0.1.15 (run 46829259797) não publicou: instalador NSIS assinado e com `.sig` do updater; falhou na verificação final de proveniência do relay MCP (tarefa 2.8); macOS sem runner. Segue como v0.1.16.
  > v0.1.16 (run 46837657365) não publicou: o diagnóstico novo apontou o `Cargo.toml` reescrito pelo Tauri (tarefa 2.8); macOS sem runner. Segue como v0.1.17.
  > v0.1.17 (run 46850430253) não publicou: verificação do relay passou; Windows falhou na verificação final do navegador embutido, com o Chrome assinado no lugar pelo Tauri (tarefa 2.9); macOS sem runner. Segue como v0.1.18.
  > v0.1.18 (tag `dad76a30`, run `46863499170`): Windows NSIS build passou em 2026-12-02; reexecução dos jobs falhos em 2026-12-07 concluiu `macOS universal build` e `Publish the release` com sucesso (`2026-12-07T04:33:18Z`, ID `RE_kwDOUtZVDc4cH1RU`).
- [x] 3.3 `latest.json` (endereço novo e antigo) mostra a versão publicada com `darwin-aarch64`, `darwin-x86_64` e `windows-x86_64`
  > Verificado em 2026-12-07 via `curl -sL` nos endpoints `guivarelaxp/os-clovy` e `guilhermexp/os-clovy`: ambos devolvem `version: "0.1.18"`, `pub_date: "2026-12-07T04:32:56Z"`, com `darwin-aarch64`, `darwin-x86_64` e `windows-x86_64` apontando para os pacotes em `guivarelaxp/os-clovy/releases/download/v0.1.18/`.

## Workflow follow-up

- Dono importa o `.cer` no Windows e aceita a atualização; arquivar, `/sync`, `/cleanup`.
