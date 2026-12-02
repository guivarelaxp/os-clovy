## MODIFIED Requirements

### Requirement: Fonte única e verificada de atualizações
O build de release SHALL buscar atualizações só no manifesto `latest.json` do release mais recente (não prerelease) de `guivarelaxp/os-clovy`, num único canal estável. O app MUST instalar um pacote só quando a assinatura dele for válida para a chave pública do updater embutida no app; pacote sem assinatura ou com assinatura de outra chave MUST ser recusado sem alterar a instalação.

#### Scenario: Atualização válida
- **WHEN** o manifesto anuncia uma versão maior que a instalada, com pacote assinado pela chave do dono
- **THEN** o app oferece a versão nova
- Test: integration — prova no app de release instalado com a versão anterior

#### Scenario: Assinatura inválida
- **WHEN** o pacote anunciado não confere com a chave pública do app
- **THEN** a instalação falha com mensagem de erro e a versão instalada continua funcionando
- Test: unit — configuração do updater com a chave pública do dono e endpoint único; o plugin recusa assinatura de outra chave (prova manual com manifesto local adulterado)

#### Scenario: Sem versão nova
- **WHEN** o manifesto anuncia a mesma versão ou uma menor
- **THEN** o app não mostra aviso e, na verificação manual, informa que está atualizado
- Test: unit — decisão de oferecer atualização por comparação de versão

#### Scenario: App instalado antes da transferência
- **WHEN** um app de release que ainda consulta `guilhermexp/os-clovy` verifica atualizações depois da transferência para `guivarelaxp/os-clovy`
- **THEN** o GitHub redireciona o manifesto para o repositório novo e o app recebe a versão publicada lá, assinada pela mesma chave
- Test: integration — `curl -sIL` do endereço antigo termina no `latest.json` de `guivarelaxp/os-clovy` com a versão nova
