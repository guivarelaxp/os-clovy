## ADDED Requirements

### Requirement: Pacotes sem subsistemas obsoletos do agente
Os pacotes de release macOS e Windows MUST NOT empacotar navegador embutido, uso do computador ou skills embutidas. Os scripts de build e verificação de release MUST falhar se qualquer artefato residual desses subsistemas aparecer no bundle ou instalador final, preservando `clovy-mcp`, transcrição local macOS, auxiliares de áudio/vídeo/ditado, assinaturas, notarização, Authenticode e `latest.json`.

#### Scenario: Verificação do bundle macOS após remoção
- **WHEN** `scripts/build-macos-release.sh` empacota e verifica `Clovy.app` universal
- **THEN** não prepara nem testa `agent-browser` ou `computer-use`, falha se existir `agent-browser`, `computer-use`, `Clovy Computer Use Driver`, `agent-desktop` ou `agent-skills` em `Contents/Resources`, mantém `Clovy Local Transcriber.app` e `clovy-mcp` válidos e passa `codesign --verify --deep --strict`

#### Scenario: Verificação do instalador Windows após remoção
- **WHEN** `scripts/build-windows.ps1` e `scripts/verify-windows-artifacts.ps1` empacotam e verificam o instalador NSIS
- **THEN** não preparam `agent-browser` ou `computer-use`, falham se existir `clovy-agent-browser`, `agent-desktop`, `clovy-computer-use-driver`, `native/agent-browser`, `native/bin/computer-use` ou `native/agent-skills` no payload extraído, e confirmam assinatura Authenticode válida e consistente para o instalador, `clovy.exe` e `clovy-mcp.exe`
