# Proposal

## Why

O Clovy no Windows parou de atualizar: a última release com instalador Windows foi a v0.1.5. Desde 01/11 o build Windows exige um PFX de assinatura de código nos secrets, que nunca foram configurados, então os releases saem só para macOS (`CLOVY_RELEASE_PLATFORMS=macos`). O `latest.json` fica sem entrada Windows e o updater do app Windows falha com "none of the fallback platforms [windows-x86_64-nsis, windows-x86_64]". O dono decidiu (2026-12-02) usar um certificado próprio, autoassinado, em vez de comprar um.

## What Changes

- O dono gera um certificado de assinatura de código autoassinado; o PFX e a senha vão para os secrets `WINDOWS_CERTIFICATE` e `WINDOWS_CERTIFICATE_PASSWORD`, e uma cópia fica fora do repositório com o dono.
- No runner efêmero do release, quando o certificado importado for autoemitido, o script de preparação também o registra como raiz confiável e editor confiável da máquina descartável, para que a verificação de Authenticode `Valid` do build passe.
- `CLOVY_RELEASE_PLATFORMS` volta para `all`: o próximo release publica Mac e Windows, e o `latest.json` volta a ter `windows-x86_64`.
- Documentação do release Windows e do Computer Use passa a explicar o certificado próprio e a importação do `.cer` público no Windows do dono (necessária para o Computer Use, que valida a cadeia em tempo de execução).

## Capabilities

### New Capabilities

### Modified Capabilities
- `release-distribution`: o requisito "Assinatura dos pacotes" passa a aceitar certificado próprio do dono, com Authenticode válido no runner e nas máquinas que confiam nesse certificado.

## Impact

- `scripts/prepare-windows-release-certificate.ps1` e teste novo `src/test/windows-release-certificate.test.mjs`.
- `docs/release-windows.md`.
- Secrets e variável do repositório `guivarelaxp/os-clovy` (operação do dono, sem conteúdo no repositório).
- Release seguinte (v0.1.11) com Windows.
