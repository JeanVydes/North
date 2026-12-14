# North

Infraestructura Rust para componer runtimes de inferencia. North admite y supervisa ejecuciones, preserva estado e identidad y aplica autoridad; el consumidor decide qué hacer con cada resultado. No es un agente de programación, ni una migración de Norte Code.

El runtime se puede embeber. Su daemon expone RAEP 2 y la única aplicación cliente del proyecto es la CLI, basada en raep-client. Norte SDK proporciona la ejecución de inferencia y el transporte del proveedor; ICR aporta conocimiento verificable sobre bindings y capacidades, nunca permisos.

**Estado: primer corte local bajo revisión, no candidato de release.** El daemon y la CLI comparten RAEP 2 sobre WebSocket; la inferencia inicial es de texto con selección explícita o verificada por ICR y storage SQLite detrás del contrato portable. No se distribuye todavía un paquete. Véanse la [arquitectura normativa](ARCHITECTURE.md), el [registro de requisitos](docs/traceability.md) y los [gates de aceptación](docs/acceptance.md). Los tres originales, en [docs/mandate](docs/mandate/), determinan el alcance.


## Verificar desde el repositorio

En Linux, con Rust estable, 1.89.0, Python 3, cargo-deny y cargo-machete, ejecuta `sh scripts/verify.sh`. El test usa los binarios reales y un proveedor SSE local determinista: no necesita credenciales de un servicio ni ejecuta solicitudes live. La prueba ICR usa la revisión bloqueada de su registro, no un checkout hermano. El gesto de lanzar el servicio es `north service run --config <perfil>`; la CLI conecta al origen explícito. Una futura actualización de descubrimiento y gestión local no cambiará este camino remoto.

Los tests no acreditan persistencia del journal RAEP tras reinicio, recuperación desde un cursor reclamado ni fencing para respuestas de controladores. Esas capacidades no están anunciadas. No se incluyen plugins, otras aplicaciones cliente ni compatibilidad RAEP 1.
