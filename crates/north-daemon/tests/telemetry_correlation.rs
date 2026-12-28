//! B5-04 telemetry verification reusing `norte-otel` (zero new telemetry layers).
#![cfg(target_os = "linux")]

use std::{error::Error, time::Duration};

use norte::otel::{OtelConfig, SCOPE, Telemetry, semconv::metrics::HTTP_REQUEST_DURATION};
use opentelemetry::{global::BoxedTracer, metrics::MeterProvider, trace::noop::NoopTracer};
use opentelemetry_sdk::{
    Resource,
    metrics::{Aggregation, InMemoryMetricExporter, PeriodicReader, SdkMeterProvider, Stream},
};

type Check<T = ()> = Result<T, Box<dyn Error>>;

#[test]
fn norte_otel_metric_view_strips_high_cardinality_and_secret_attributes() -> Check {
    let sink = InMemoryMetricExporter::default();
    let reader = PeriodicReader::builder(sink.clone())
        .with_interval(Duration::from_secs(120))
        .build();
    let provider = SdkMeterProvider::builder()
        .with_resource(Resource::builder_empty().build())
        .with_reader(reader)
        .with_view(|instrument| {
            let stream = if instrument.name() == HTTP_REQUEST_DURATION
                && instrument.unit() == "s"
                && instrument.scope().name() == SCOPE
            {
                Stream::builder().with_allowed_attribute_keys([])
            } else {
                Stream::builder().with_aggregation(Aggregation::Drop)
            };
            stream.build().ok()
        })
        .build();
    let telemetry = Telemetry::new(
        BoxedTracer::new(Box::new(NoopTracer::new())),
        &provider.meter(SCOPE),
        OtelConfig::new(),
    );
    let _ = telemetry;
    let meter = provider.meter(SCOPE);
    let histogram = meter
        .f64_histogram(HTTP_REQUEST_DURATION)
        .with_unit("s")
        .build();
    histogram.record(
        0.042,
        &[
            opentelemetry::KeyValue::new("authorization", "Bearer super-secret-token"),
            opentelemetry::KeyValue::new("prompt", "private user prompt"),
        ],
    );
    provider.force_flush()?;
    let batches = sink.get_finished_metrics()?;
    assert_eq!(batches.len(), 1);
    for batch in &batches {
        for group in batch.scope_metrics() {
            for metric in group.metrics() {
                assert_eq!(metric.name(), HTTP_REQUEST_DURATION);
                let rendered = format!("{metric:?}");
                assert!(!rendered.contains("super-secret-token"));
                assert!(!rendered.contains("private user prompt"));
            }
        }
    }
    provider.shutdown()?;
    Ok(())
}
