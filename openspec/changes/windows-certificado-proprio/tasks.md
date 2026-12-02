# Tasks

## 1. Certificado do dono

- [x] 1.1 Gerar certificado autoassinado de assinatura de código (RSA 3072, EKU codeSigning, 5 anos, `CN=guilhermexp`) em `~/.config/clovy/release-signing/` com PFX, `.cer` e senha (modo 700/600); `openssl pkcs12 -info -nokeys` confirma o EKU e a validade
- [x] 1.2 Cadastrar `WINDOWS_CERTIFICATE` (PFX em base64) e `WINDOWS_CERTIFICATE_PASSWORD` em `guivarelaxp/os-clovy`; `gh secret list` mostra os dois

## 2. Confiança no runner efêmero

- [x] 2.1 Criar `src/test/windows-release-certificate.test.mjs` exigindo, no script de preparação, a confiança em `LocalMachine\Root` e `LocalMachine\TrustedPublisher` condicionada a `Subject -eq Issuer`, depois da checagem de runner efêmero; ver falhar (RED)
- [x] 2.2 Implementar no `scripts/prepare-windows-release-certificate.ps1`; teste passa (GREEN) e o script continua recusando execução fora do runner hospedado
- [x] 2.3 Atualizar `docs/release-windows.md` com o certificado próprio e a importação do `.cer` no Windows do dono

## 3. Release com Windows

- [ ] 3.1 Commit de entrega com gate `review-pair.sh --staged --gate` e `--verify-receipt`; push
- [ ] 3.2 `CLOVY_RELEASE_PLATFORMS=all`; `pnpm version:bump 0.1.11`, commit `release: v0.1.11`, tag `v0.1.11`; workflow `release` conclui com Mac e Windows
- [ ] 3.3 `latest.json` (endereço novo e antigo) mostra `0.1.11` com `darwin-aarch64`, `darwin-x86_64` e `windows-x86_64`

## Workflow follow-up

- Dono importa o `.cer` no Windows e aceita a atualização; arquivar, `/sync`, `/cleanup`.
