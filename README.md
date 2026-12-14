# North

Infraestructura Rust para componer runtimes de inferencia. North admite y supervisa ejecuciones, preserva estado e identidad y aplica autoridad; el consumidor decide qué hacer con cada resultado. No es un agente de programación, ni una migración de Norte Code.

El runtime se puede embeber. Su daemon expone RAEP 2 y la única aplicación cliente del proyecto es la CLI, basada en raep-client. Norte SDK proporciona la ejecución de inferencia y el transporte del proveedor; ICR aporta conocimiento verificable sobre bindings y capacidades, nunca permisos.

**Estado: primer corte local bajo revisión, no candidato de release.** El daemon y la CLI comparten RAEP 2 sobre WebSocket; la inferencia inicial es de texto con selección explícita o verificada por ICR y storage SQLite detrás del contrato portable. No se distribuye todavía un paquete. Véanse la [arquitectura normativa](ARCHITECTURE.md), el [registro de requisitos](docs/traceability.md) y los [gates de aceptación](docs/acceptance.md). Los tres originales, en [docs/mandate](docs/mandate/), determinan el alcance.


## Verificar desde el repositorio

Los procedimientos de [instalación limpia y medición](docs/verification.md) complementan el verificador.

En Linux, con Rust estable, 1.89.0, Python 3, cargo-deny y cargo-machete, ejecuta `sh scripts/verify.sh`. El test usa los binarios reales y un proveedor SSE local determinista: no necesita credenciales de un servicio ni ejecuta solicitudes live. La prueba ICR usa la revisión bloqueada de su registro, no un checkout hermano. Para iniciar y comprobar una instancia local en Linux, usa una ruta explícita en un directorio privado:

```sh
install -d -m 700 "$HOME/.north-instance"
north service run --config perfil.json --instance "$HOME/.north-instance/north.instance"
# Desde otra terminal:
north service status --instance "$HOME/.north-instance/north.instance"
```

`status` comprueba por RAEP que responde ese arranque; no usa el token del propietario ni ejecuta inferencia. Detén el proceso en foreground con Ctrl-C. El acceso de datos conserva el origen explícito con `north prompt --endpoint …`.

Para consultar el catálogo autorizado de una instancia sin crear una
sesión, configura el bearer en la variable indicada y ejecuta:

```sh
north discover --endpoint http://127.0.0.1:8123 --token-env NORTH_DAEMON_TOKEN
```

La salida JSON incluye los agentes, recursos y contratos visibles con
sus versiones y schemas. `negotiated` describe la negociación de esta
conexión, no todas las capacidades del daemon. Descubrir un contrato
no concede permiso para ejecutarlo.

Para leer el prefijo retenido de una sesión abierta, sin tomar el control:

```sh
north observe --endpoint http://127.0.0.1:8123 --token-env NORTH_DAEMON_TOKEN --session "$SESSION_ID"
```

La CLI devuelve una proyección JSON acotada de texto y estados terminales;
no ejecuta, cierra la sesión ni envía ACK. No es un historial general: si
falta el origen, el prefijo contiene una ejecución visible sin terminar o
la proyección no cabe, el comando devuelve un error. Necesitas un ID de
sesión abierta autorizado; `north prompt` sigue cerrando su propia sesión.

La composición de producción aún no acredita replay durable tras reinicio, recuperación desde un cursor reclamado ni fencing para respuestas de controladores. Esas capacidades no están anunciadas. No se incluyen plugins, otras aplicaciones cliente ni compatibilidad RAEP 1.
