//! Explicit development-only instrumentation and opt-in aggregate metrics.
#[cfg(any(all(feature="heap-profile",feature="allocator-mimalloc"),all(feature="heap-profile",feature="allocator-jemalloc"),all(feature="allocator-mimalloc",feature="allocator-jemalloc")))]
compile_error!("choose exactly one experimental global allocator");

#[cfg(all(feature="heap-profile",not(any(feature="allocator-mimalloc",feature="allocator-jemalloc"))))]
#[global_allocator]
static ALLOC:dhat::Alloc=dhat::Alloc;
#[cfg(all(feature="allocator-mimalloc",not(any(feature="heap-profile",feature="allocator-jemalloc"))))]
#[global_allocator]
static ALLOC:mimalloc::MiMalloc=mimalloc::MiMalloc;
#[cfg(all(feature="allocator-jemalloc",not(any(feature="heap-profile",feature="allocator-mimalloc"))))]
#[global_allocator]
static ALLOC:tikv_jemallocator::Jemalloc=tikv_jemallocator::Jemalloc;

#[cfg(feature="heap-profile")]
pub fn heap_profiler()->Option<dhat::Profiler>{
    // Use only isolated synthetic fixtures; keep profile files private.
    (std::env::var("V15_HEAP_PROFILE").as_deref()==Ok("1"))
        .then(||dhat::Profiler::builder().file_name("dhat-heap.json").build())
}
#[cfg(feature="tokio-console")]
pub fn init_console(){
    // Bind only loopback, do not add a Railway domain or port forwarding.
    if std::env::var("V15_TOKIO_CONSOLE").as_deref()==Ok("1"){
        console_subscriber::ConsoleLayer::builder().server_addr(([127,0,0,1],5555)).init();
    }
}

#[cfg(feature="otel-metrics")]
mod otel{
    use opentelemetry::{global,KeyValue,metrics::{Counter,Histogram,Gauge}};
    use opentelemetry_otlp::WithExportConfig;
    use opentelemetry_sdk::metrics::SdkMeterProvider;
    use std::{sync::{LazyLock,atomic::{AtomicBool,Ordering}},time::Duration};
    static ACTIVE:AtomicBool=AtomicBool::new(false);
    static REST_COUNT:LazyLock<Counter<u64>>=LazyLock::new(||global::meter("bea").u64_counter("bea.rest.requests").build());
    static REST_LATENCY:LazyLock<Histogram<f64>>=LazyLock::new(||global::meter("bea").f64_histogram("bea.rest.duration").with_unit("ms").build());
    static MEMORY:LazyLock<Gauge<u64>>=LazyLock::new(||global::meter("bea").u64_gauge("bea.container.memory").with_unit("By").build());
    pub struct Guard(SdkMeterProvider);
    impl Drop for Guard{fn drop(&mut self){ACTIVE.store(false,Ordering::Release);let _=self.0.shutdown();}}
    pub fn init()->anyhow::Result<Option<Guard>>{
        if std::env::var("V15_OTEL_ENABLED").as_deref()!=Ok("1"){return Ok(None)}
        let raw=std::env::var("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT")?;
        let url=reqwest::Url::parse(&raw)?;
        anyhow::ensure!(url.username().is_empty()&&url.password().is_none()&&url.query().is_none()&&url.fragment().is_none()&&url.host_str().is_some()&&
            (url.scheme()=="https"||(url.scheme()=="http"&&matches!(url.host_str(),Some("localhost"|"127.0.0.1"|"[::1]")))),"invalid metrics endpoint");
        let exporter=opentelemetry_otlp::MetricExporter::builder().with_http()
            .with_endpoint(raw).with_timeout(Duration::from_secs(5)).build()?;
        let provider=SdkMeterProvider::builder().with_periodic_exporter(exporter).build();
        global::set_meter_provider(provider.clone());
        ACTIVE.store(true,Ordering::Release);
        Ok(Some(Guard(provider)))
    }
    pub fn rest(status:u16,elapsed:Duration){
        if !ACTIVE.load(Ordering::Acquire){return}
        let labels=[KeyValue::new("http.response.status_code",i64::from(status))];
        REST_COUNT.add(1,&labels);
        REST_LATENCY.record(elapsed.as_secs_f64()*1000.0,&labels);
    }
    pub fn memory(bytes:u64){if ACTIVE.load(Ordering::Acquire){MEMORY.record(bytes,&[]);}}
}
#[cfg(feature="otel-metrics")]
pub use otel::init as init_otel;
pub fn record_rest(status:u16,elapsed:std::time::Duration){
    #[cfg(feature="otel-metrics")] otel::rest(status,elapsed);
    #[cfg(not(feature="otel-metrics"))] let _=(status,elapsed);
}
pub fn record_memory(bytes:u64){
    #[cfg(feature="otel-metrics")] otel::memory(bytes);
    #[cfg(not(feature="otel-metrics"))] let _=bytes;
}
