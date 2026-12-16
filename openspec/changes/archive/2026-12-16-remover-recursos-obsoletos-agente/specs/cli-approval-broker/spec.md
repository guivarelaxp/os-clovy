## REMOVED Requirements

### Requirement: Turnos não assistidos não pedem aprovação
**Reason**: O subsistema de rotinas (único produtor de turnos não assistidos no Clovy) foi retirado.
**Migration**: Não existem mais execuções automáticas de rotinas; chamadas externas autenticadas continuam passando pelo broker externo de aprovação.
