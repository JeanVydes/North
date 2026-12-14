# Decisión 0002: consulta del estado de una ejecución

Estado: propuesto como segundo corte después del PR #1; no es el cierre de
W12. Reduce el alcance a una consulta real sobre una ejecución de una sesión
abierta, sin adelantar las mutaciones, hooks, plugins ni nuevas políticas.

## Un dueño por frontera

- El runtime conserva el snapshot y sus tipos de lifecycle, revisión y
  uso. No incorpora registro, protocolo, dependencia de codecs ni un trait
  nuevo para una sola consulta.
- La composición privada del daemon expone `north.execution.status` versión
  `1` con el `OperationRegistry` tipado de RAEP. Un DTO de entrada vacío
  y cerrado y un DTO de salida concreto producen los schemas que aplica
  RAEP. El core no interpreta nombres ni JSON. No hay acceso a texto,
  credenciales, observaciones crudas ni información de otras ejecuciones.
- RAEP es el único punto de descubrimiento y dispatch. Discover filtra por
  alcance, Invoke pide Observe sobre un Execution ID exacto y el server
  verifica que el recurso pertenezca al attachment de esa sesión. El host
  revalida principal y recurso contra el contexto autorizado; no toma
  un ID de sesión aportado en los argumentos como prueba de autoridad.
- El adapter de persistencia hace la lectura bajo un snapshot transaccional:
  propietario, scope, ejecución y sesión padre aún abierta. No reserva
  escritura, consume eventos ni accede al proveedor. Una ejecución sin
  sesión padre no se expone, aunque el consumidor embebido pueda verla.

## Semántica y límite de autoridad

Una consulta aceptada devuelve su snapshot al punto de lectura, no una
suscripción. Si el cierre de la sesión precede a ese punto, la lectura
se rechaza. Si la consulta ya obtuvo el snapshot, cerrar posteriormente
no retira el resultado. Una repetición con el mismo identificador de
invocación puede devolver un recibo anterior, sujeto a los controles de
RAEP; para solicitar una lectura nueva se usa un identificador nuevo.
No extrapolar esto al fencing de acciones mutantes ni a revocación en
caliente. No se anuncia capacidad adicional ni se cambia el wire.

La revisión y los contadores preservan los valores enteros exactos de
RAEP. La falta de un contador no significa cero. El estado no contiene
códigos de proveedor, cursor de replay ni la causa privada de un fallo.

## Evidencia requerida

Con un peer oficial, comprobar descubrimiento autorizado, consulta tras
un único Submit, coincidencia entre terminal y snapshot, rechazo de
argumentos inesperados y de un recurso desde otra sesión, sin un segundo
envío al proveedor. Verificar también localmente aislamiento por owner,
estado tras cierre y ausencia de escritura. Un fixture tipado embebido
corrobora que no se requiere Serde. El corte no acredita operaciones
heterogéneas de producto, revocación activa, interacción protegida,
discovery fuera del daemon local ni recuperación.
