# North

Infraestructura Rust para componer runtimes de inferencia. North admite y supervisa ejecuciones, preserva estado e identidad y aplica autoridad; el consumidor decide qué hacer con cada resultado. No es un agente de programación, ni una migración de Norte Code.

El runtime se puede embeber. Su daemon expone RAEP 2 y la única aplicación cliente del proyecto es la CLI, basada en raep-client. Norte SDK proporciona la ejecución de inferencia y el transporte del proveedor; ICR aporta conocimiento verificable sobre bindings y capacidades, nunca permisos.

**Estado: arquitectura en revisión (fase 0).** No se distribuye todavía un binario. Véanse la [arquitectura normativa](ARCHITECTURE.md), el [registro de requisitos](docs/traceability.md) y los [gates de aceptación](docs/acceptance.md). Los tres originales, en [docs/mandate](docs/mandate/), determinan el alcance.
