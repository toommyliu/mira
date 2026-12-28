use std::sync::{Arc, OnceLock};

use mira_lite::{ApiError, HttpClient, MapCache};
use reqwest::Method;
use url::Url;

use crate::net::{HttpRequest, Net};

pub(crate) fn shared_map_cache() -> MapCache {
    static CACHE: OnceLock<MapCache> = OnceLock::new();
    CACHE.get_or_init(MapCache::new).clone()
}

pub(crate) struct NetHttpClient {
    net: Arc<Net>,
    rt: tokio::runtime::Handle,
}

impl NetHttpClient {
    pub(crate) fn new(net: Arc<Net>, rt: tokio::runtime::Handle) -> Self {
        Self { net, rt }
    }

    fn execute(&self, request: HttpRequest) -> Result<Vec<u8>, ApiError> {
        let net = Arc::clone(&self.net);
        self.rt.block_on(async move {
            let response = net
                .fetch(request)
                .await
                .map_err(|error| ApiError::Http(error.to_string()))?;
            if !(200..300).contains(&response.status) {
                return Err(ApiError::Http(format!("HTTP {}", response.status)));
            }
            let mut body = Vec::new();
            while let Some(chunk) = response
                .body
                .next_chunk()
                .await
                .map_err(|error| ApiError::Http(error.to_string()))?
            {
                body.extend_from_slice(&chunk);
            }
            Ok(body)
        })
    }
}

impl HttpClient for NetHttpClient {
    fn get_bytes(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        let url = Url::parse(url).map_err(|error| ApiError::Http(error.to_string()))?;
        self.execute(HttpRequest {
            method: Method::GET,
            url,
            headers: Vec::new(),
            body: None,
        })
    }

    fn post_form(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        form: &[(&str, &str)],
    ) -> Result<String, ApiError> {
        let url = Url::parse(url).map_err(|error| ApiError::Http(error.to_string()))?;
        let mut encoded = url::form_urlencoded::Serializer::new(String::new());
        for &(key, value) in form {
            encoded.append_pair(key, value);
        }
        let body = encoded.finish().into_bytes();
        let bytes = self.execute(HttpRequest {
            method: Method::POST,
            url,
            headers: headers
                .iter()
                .map(|&(name, value)| (name.to_owned(), value.to_owned()))
                .collect(),
            body: Some((body, "application/x-www-form-urlencoded".to_owned())),
        })?;
        String::from_utf8(bytes)
            .map_err(|error| ApiError::Parse(format!("response was not valid UTF-8: {error}")))
    }
}
