## MODIFIED Requirements

### Requirement: Assinatura dos pacotes
Os pacotes de atualização SHALL ser assinados com a chave privada do updater do dono, lida só dos secrets do repositório; a chave MUST NOT aparecer em log, artefato ou arquivo do repositório. O build do Mac SHALL usar assinatura ad hoc quando não houver secrets de identidade Apple, e SHALL assinar com a identidade e notarizar quando os secrets de identidade e de notarização existirem. O instalador Windows selecionado SHALL ter Authenticode válido com o certificado de assinatura do dono, que pode ser emitido por uma autoridade ou autoassinado; macos MUST NOT exigir credenciais Windows. Com certificado autoassinado, o runner efêmero do release SHALL confiar nesse certificado só dentro da própria máquina descartável antes de assinar e verificar, e um certificado emitido por autoridade MUST NOT ser adicionado às raízes confiáveis.

#### Scenario: Sem secrets Apple
- **WHEN** macos está selecionado e o repositório só tem os secrets do updater
- **THEN** o build do Mac sai com assinatura ad hoc, sem notarização, e o release é publicado
- Test: integration — publicação Mac-only0.1.6; não qualifica Windows

#### Scenario: Com secrets Apple
- **WHEN** os secrets de identidade e de notarização da Apple existem
- **THEN** o app, os auxiliares e o `.dmg` saem assinados por essa identidade e o `.dmg` é notarizado e grampeado
- Test: unit — teste do script de build do Mac decide entre ad hoc e identidade pelas variáveis presentes (sem executar `codesign`)

#### Scenario: Certificado Windows autoassinado do dono
- **WHEN** all está selecionado e `WINDOWS_CERTIFICATE` contém um certificado autoassinado do dono
- **THEN** o runner efêmero registra esse certificado como confiável só nele, o instalador e os binários saem assinados com Authenticode `Valid` no runner e o release publica a entrada Windows no `latest.json`
- Test: unit — `src/test/windows-release-certificate.test.mjs` fixa a confiança condicionada a certificado autoemitido no runner efêmero; integration — release real com Windows

#### Scenario: Certificado Windows emitido por autoridade
- **WHEN** `WINDOWS_CERTIFICATE` contém um certificado cujo emissor é diferente do titular
- **THEN** nenhuma raiz ou editor confiável é adicionado ao runner e a verificação depende da cadeia pública
- Test: unit — mesmo teste, condição de autoemissão
