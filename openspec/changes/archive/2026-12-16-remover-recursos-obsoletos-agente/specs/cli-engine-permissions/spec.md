## ADDED Requirements

### Requirement: Modo de aprovação derivado da segurança sem rotinas
O modo de aprovação de cada execução SHALL ser derivado do modo de segurança gravado para essa execução (`unrestricted` dispensa aprovações das ferramentas do Clovy; `sandboxed` mantém as aprovações), sem segundo controle de aprovação e mantendo pedidos de esclarecimento aguardando o usuário.

#### Scenario: Conversa nova em "Sem restrições"
- **WHEN** o usuário começa uma conversa em "Sem restrições" e o agente pede uma ferramenta de escrita do Clovy
- **THEN** o pedido é aprovado automaticamente com recibo, sem cartão de aprovação

#### Scenario: Conversa em "Em sandbox"
- **WHEN** o agente pede uma ferramenta de escrita do Clovy numa conversa em "Em sandbox"
- **THEN** o cartão de aprovação aparece, mesmo que a conversa tenha um `approval_mode` legado igual a bypass

## REMOVED Requirements

### Requirement: Modo de aprovação derivado do modo de segurança
**Reason**: O cenário `Rotina em "Sem restrições"` foi aposentado junto com a remoção do subsistema de rotinas.
**Migration**: O comportamento vigente para sessões `sandboxed` e `unrestricted` continua definido em `Modo de aprovação derivado da segurança sem rotinas`.
