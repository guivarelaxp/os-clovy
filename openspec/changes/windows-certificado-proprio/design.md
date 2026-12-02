# Design

## Context

`prepare-windows-release-certificate.ps1` importa o PFX em `Cert:\CurrentUser\My` do runner efêmero e exporta o thumbprint. `verify-windows-artifacts.ps1` exige `Get-AuthenticodeSignature` com status `Valid` no instalador, no app, no relay MCP e no helper/engine do Computer Use, todos com o mesmo thumbprint. Em tempo de execução, `computer_use_windows.rs` (`verified_signer`) usa `WinVerifyTrust`, que exige cadeia confiável na máquina do usuário.

## Goals / Non-Goals

**Goals:**
- Publicar o Windows de novo com um certificado sem custo, mantendo as verificações de assinatura existentes.

**Non-Goals:**
- Relaxar `verify-windows-artifacts.ps1` ou a checagem de `WinVerifyTrust` do Computer Use.
- Eliminar o aviso do SmartScreen na instalação manual (exige certificado de autoridade).

## Decisions

- **Confiar no autoassinado só no runner efêmero.** Depois do import, se `Subject -eq Issuer` (autoemitido), o script adiciona o certificado público a `Cert:\LocalMachine\Root` e `Cert:\LocalMachine\TrustedPublisher`. O runner hospedado é descartável e roda como administrador; nada persiste. Alternativa descartada: aceitar `UnknownError` na verificação, que enfraqueceria o contrato para todos os casos.
- **Certificado de autoridade não é tocado.** A condição de autoemissão evita colocar a cadeia de um certificado comprado nas raízes.
- **Gerar o certificado fora do repositório.** RSA 3072, EKU `codeSigning`, validade de 5 anos, titular `CN=guilhermexp` para coincidir com o `publisher` do `tauri.windows.conf.json`. PFX, `.cer` e senha ficam em `~/.config/clovy/release-signing/` (modo 700/600) e nos secrets; nunca no git.

## Risks / Trade-offs

- [Computer Use no Windows recusa os binários sem confiar no `.cer`] → o dono importa o `.cer` uma vez em "Autoridades de Certificação Raiz Confiáveis" e "Editores Confiáveis"; documentado em `docs/release-windows.md`.
- [O build Windows não roda no CI desde 01/11 e pode falhar por outro motivo] → o release é tudo-ou-nada; falha não publica nada e o Mac continua no último release. Corrigir e reenviar nova tag.
- [Perda do PFX] → cópia local com o dono; um certificado novo funciona para releases futuras, só exige reimportar o `.cer` novo.

## Migration Plan

1. Gerar certificado, cadastrar secrets, guardar cópia local.
2. Ajuste do script + teste + docs; commit com gate.
3. `CLOVY_RELEASE_PLATFORMS=all`; release v0.1.11.
4. Dono importa o `.cer` no Windows e aceita o update.
