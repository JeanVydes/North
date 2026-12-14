# Decisiones de vocabulario y frontera

## Vocabulario adicional

No todos los términos se convierten en tipos. Identidad propia sólo si se correlaciona, autoriza o conserva de forma independiente.

| Término | Semántica normativa y límite |
|---|---|
| Runtime / Host / Service / Daemon | Runtime posee ejecución/lifecycle; host autoriza y compone capacidades; service es una instancia configurada, no un trait universal; daemon supervisa su proceso y transportes. |
| Adapter | Traducción explícita hacia un sistema externo y sus fallos; no decide política ni recibe autoridad implícita. |
| Execution / Attempt / Invocation | Execution es trabajo admitido, con terminal único; attempt es una ocasión de intento dentro de la ejecución, inicialmente una sola, nunca retry automático; invocation es una petición a una operación con correlación y recibo, que puede devolver inmediatamente o admitir ejecución. ID de cada uno sólo si tiene lifecycle/correlación propios. |
| Admission / Effect | Admission ordena precondiciones y reserva el trabajo; effect cruza frontera externa y no se revierte al cancelar. Nunca se infiere de haber observado un lease. |
| Result / Outcome | Result son datos tipados de la operación, posiblemente parciales. Outcome expresa conclusión de la ejecución y si un efecto pudo suceder. El primero no reemplaza al segundo. |
| State / Record / Revision | Estado canónico bajo dueño; record es persistencia de un hecho/transición, no formato SQL ni un evento de socket; revision es un token de concurrencia, no reloj ni posición RAEP. |
| Resource / Reference | Recurso provisto por un dueño y obtenido sólo con autorización; referencia lo identifica o queda ausente, nunca concede acceso ni causa fetch. |
| Scope / Principal / Authority / Grant | Scope delimita pertenencia, principal identifica al caller, autoridad permite decidir de acuerdo con política vigente, grant es permiso revocable del host, no descriptor ni hecho. |
| Capability / Contract | Capability es soporte técnico de un mecanismo; siempre calificar si es protocolaria, SDK/modelo u ofrecida por una extensión. Contract fija tipos, efectos, scope e invariantes verificables. |
| Extension / Plugin | Extensión es un consumidor o sustituto ligado por contrato; plugin es carga/distribución de código; esta campaña no implementa plugins. |
| Layer / Strategy | Layer compone comportamiento mediante un contrato existente y no toma autoridad; Strategy elige comportamiento, fuera del core. |
| Observation / Event | Observación es proyección canónica acotada del estado North, correlacionable y sin mutación; evento es representación externa de una observación o señal protocolaria, no segunda fuente. |
| Interaction | Pregunta/respuesta correlacionada a un scope/ejecución; vencimiento, audiencia y settlement de un uso; no es una política Approval. |
| Lease / Fence | Lease representa vigencia temporal y ámbito de una asignación; fence impide nuevas admisiones de dueños obsoletos, debe compararse en punto de mutación. RAEP attachment/controller no equivale al fence de aplicación. |
| Checkpoint / Recovery | Checkpoint es estado observable y cursor coherentes dentro de un dueño; recovery reconstruye estado comprobado después de una falla, nunca decide retomar. |
| Binding | Identidad autorizada de vendor/wire/service/model efectivo, asociada a la revisión pertinente; ni elección automática ni sinónimo de registro ICR. |

Core no requiere conversación, sesión RAEP ni agente persistente. Un scope explícito de aplicación puede admitir inferencia aislada u operación sin inferencia. El adaptador RAEP resuelve (principal, scope, sesión de North, attachment) mediante vínculo validado; el dominio no usa el ID protocolario. No se introduce grafo padre-hijo en esta campaña; cada referencia válida se confirma antes de commit, una ausente se rechaza y no se crea implícitamente.

## Disposición de los 30 vectores (§10)

| Vector | Frontera y justificación |
|---|---|
| Session | Composición/adaptador RAEP: agrupación con vínculo de scope; no requisito de toda ejecución ni conversación. |
| Agent | Descripción pública del servicio RAEP, no entidad de dominio persistente ni política. |
| Agent loop | Futuro consumidor de resultados/operaciones, no plantilla impuesta. |
| Turn | No aplicable: ningún owner en North; respectar discriminadores upstream sólo en el adapter. |
| Fork | Futuro uso de referencias y autorización, no tipo, operación ni UI ahora. |
| Rewind | Futuro uso de revisiones y mutations; no editar historial canónico. |
| History | Core conserva registros de lifecycle/outcome/authority; proyección conversacional no pertenece al core. |
| Context | Input tipado al SDK, no selección, compaction, memoria ni dependencia de conversación. |
| Job | No entidad separada; ejecución con ID y lifecycle cubre trabajo autónomo limitado. |
| Scheduler | Core admission/supervision/limits fairness local, no política de prioridades ni scheduling distribuido. |
| Queue | Mecanismo limitado del supervisor/adapter; presión explícita y no una segunda base de jobs. |
| Agent hierarchy | Fuera de alcance, no relación implícita owner/padre. |
| Background work | Propiedad de ejecución supervisada independiente de la conexión; no class paralelo. |
| Attachment | Primitiva protocolaria RAEP, no scope o autoridad North por sí sola. |
| Model selection | Host amarra binding explícito o asistido por ICR; SDK lo valida, estrategia autónoma fuera. |
| Retry | Un attempt inicial; esperas/reties bajo política SDK explícita. No reenvío automático, ni policy genérica ahora. |
| Recovery | Core de estado, adapter protocolario para replay; consumidor decide continuación. |
| Approval | Caso futuro de interacción y grants; autoridad del host, no política ni operación hard-coded. |
| Budget | Host asigna, core aplica límites y contabiliza con unidades/ausencia; no pricing/scheduler. |
| Workspace | Scope genérico para owner, no carpetas ni concepto de coding agent. |
| Memory | Fuera de alcance: no semántica de recall, sustitución ni memoria conversacional en runtime. |
| Artifact | Recurso sólo si existe un uso con dueño, no categoría general ni store de bytes por anticipado. |
| Command | Contrato de operación, con exposición concreta; algunos comandos CLI legítimos administran el daemon. |
| Tool | Tool schema/roundtrip del SDK en adapter; comparte autorización/operación cuando aplica, sin ejecutar automáticamente. |
| Action | Operación tipada con clasificación de efecto; no infraestructura privada paralela. |
| Event | Observación North y projection RAEP son dueños distintos; commit antes de delivery. |
| Hook | Futuro contrato sólo si hay un punto real de observación/intercepción; no callbacks universales. |
| Layer | Reusar Norte Layer/Continuation para inferencia; composición estática para otros contratos demostrados; no framework paralelo. |
| View | Proyección declarada autorizada independiente de UI; RAEP Presentation cuando esté disponible y probada. |
| Plugin | No aplica: no carga dinámica ni fixtures instalables; demostrar sustitución con consumidores de test. |
