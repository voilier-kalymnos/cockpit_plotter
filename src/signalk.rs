use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use serde_json::Value;
use std::process::Command;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    connect_async, tungstenite::Error as WsError, tungstenite::Message, MaybeTlsStream,
    WebSocketStream,
};

pub type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub const SIGNALK_URL: &str = "192.168.3.2";
pub const USERNAME: &str = "screen";
const PASSWORD: &str = "screen";
const SOURCE: &str = "screen.map";

const POSITION_PATH: &str = "navigation.position";
const WP_DIST_PATH: &str = "navigation.courseRhumbline.nextPoint.distance";
const WP_ANGLE_PATH: &str = "navigation.courseRhumbline.nextPoint.bearingTrue";
const COG_PATH: &str = "navigation.courseOverGroundLastMinute";
const SOG_PATH: &str = "navigation.speedOverGroundLastMinute";
const DEPTH_PATH: &str = "environment.depth.belowSurface";
const STATE_PATH: &str = "screen.map.state";
const ZOOM_PATH: &str = "screen.map.zoom";
const NIGHT_PATH: &str = "screen.map.night";

const SUBSCRIBED_PATHS: [&str; 9] = [
    POSITION_PATH,
    WP_DIST_PATH,
    WP_ANGLE_PATH,
    COG_PATH,
    SOG_PATH,
    DEPTH_PATH,
    STATE_PATH,
    ZOOM_PATH,
    NIGHT_PATH,
];

/// Les donnees SignalK collectees au fil de l'eau
#[derive(Debug, Default, Clone)]
pub struct SignalKData {
    pub zoom: i32,
    pub night: u8,
    pub latitude: f64,
    pub longitude: f64,
    pub cog: f64,
    pub sog: f64,
    pub depth: f64,
    pub wp_dist: f64,
    pub wp_angle: f64,
}

/// Le client complet : connexion WebSocket + dernieres donnees connues
pub struct SignalKClient {
    write: SplitSink<WsStream, Message>,
    read: SplitStream<WsStream>,
    pub data: SignalKData,
    url: String,
}

impl SignalKClient {
    /// Se connecte (avec retry automatique) et cree le client
    pub async fn connect() -> Self {
        let url = "ws://".to_owned() + SIGNALK_URL + "/signalk/v1/stream?subscribe=none";
        let ws_stream = wait_for_signalk_connection(&url).await;
        let (write, read) = ws_stream.split();

        SignalKClient {
            write,
            read,
            data: SignalKData::default(),
            url: url.to_string(),
        }
    }

    /// Reconnecte (par ex. apres une coupure), en gardant les dernieres donnees
    pub async fn reconnect(&mut self) {
        let ws_stream = wait_for_signalk_connection(&self.url).await;
        let (write, read) = ws_stream.split();
        self.write = write;
        self.read = read;
    }

    /// Lit le prochain message et met a jour `self.data` si c'est du SignalK delta
    pub async fn next_update(&mut self) -> Option<String> {
        while let Some(msg) = self.read.next().await {
            match msg {
                Ok(Message::Text(text)) => {
                    //let mess = "none";
                    if let Ok(json) = serde_json::from_str::<serde_json::Value>(text.as_str()) {
                        match self.decode_updates(json) {
                            Ok(message) => return Some(message),
                            Err(_) => continue,
                        }
                    }
                }
                Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => continue,
                Ok(Message::Close(_)) => return None,
                Err(e) => {
                    eprintln!("Erreur de lecture WebSocket: {}", e);
                    return None;
                }
                _ => continue,
            }
        }
        None
    }

    /// verifie que le premier message du sereveur est bien reçu
    pub async fn check_connect(&mut self) -> bool {
        let msg = self.read.next().await;
        match msg {
            Some(Ok(Message::Text(text))) => {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(text.as_str()) {
                    //println!("json {}",json);
                    let status = &json["name"];
                    {
                        if status == "signalk-server" {
                            println!("connection ok");
                            return true;
                        } else {
                            println!("connection failed");
                            return false;
                        }
                    }
                }
            }
            Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => return false,
            Some(Ok(Message::Close(_))) => return false,
            Some(Err(e)) => {
                eprintln!("Erreur de lecture WebSocket: {}", e);
                return false;
            }
            _ => return false,
        }
        false
    }

    /// verifie que le login a fonctionné
    pub async fn check_login(&mut self) -> bool {
        let msg = self.read.next().await;
        match msg {
            Some(Ok(Message::Text(text))) => {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(text.as_str()) {
                    //println!("json {}",json);
                    let status = &json["statusCode"];
                    if status == 200 {
                        println!("login ok");
                        return true;
                    } else {
                        println!("login failed");
                        return false;
                    }
                }
            }
            Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => return false,
            Some(Ok(Message::Close(_))) => return false,
            Some(Err(e)) => {
                eprintln!("Erreur de lecture WebSocket: {}", e);
                return false;
            }
            _ => return false,
        }
        false
    }

    /// suscribe les paths du tableau SUBSRBES_PATH au sever signalk
    pub async fn subscribe(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        #[derive(Serialize, Deserialize)]
        struct Subscribe {
            context: String,
            subscribe: Vec<Delta>,
        }

        #[derive(Serialize, Deserialize)]
        struct Delta {
            path: String,
            format: String,
            //period : u32,
            //policy: String,
            //#[serde(rename = "minPeriod")] // Assure la compatibilité avec le JSON de Signal K
            //min_period: u32,
        }

        println!("subscribe path à Signalk");
        let deltas: Vec<Delta> = SUBSCRIBED_PATHS
            .iter()
            .map(|path| Delta {
                path: path.to_string(),
                format: "delta".to_string(),
                //period: PERIOD_MS,
                //policy: "instant".to_string(), // "instant" pousse les données dès qu'elles changent
                //min_period: PERIOD_MS,
            })
            .collect();

        let payload = Subscribe {
            context: "vessels.self".to_string(),
            subscribe: deltas,
        };
        let json_string = serde_json::to_string(&payload)?;
        self.write.send(Message::Text(json_string.into())).await?;
        Ok(())
    }

    /// login au serveur signalk
    pub async fn login(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        #[derive(Serialize, Deserialize)]
        struct Login {
            #[serde(rename = "requestId")]
            request_id: String,
            login: Credential,
        }

        #[derive(Serialize, Deserialize)]
        struct Credential {
            username: String,
            password: String,
        }
        println!("login to server signalk...");
        let payload = Login {
            request_id: "1234-45653-343454".to_string(),
            login: Credential {
                username: USERNAME.to_string(),
                password: PASSWORD.to_string(),
            },
        };

        let json_string = serde_json::to_string(&payload)?;
        self.write.send(Message::Text(json_string.into())).await?;

        Ok(())
    }

    /// interpretes les messages updates
    fn decode_updates(&mut self, v: Value) -> Result<String, Box<dyn std::error::Error>> {
        if let Some(updates) = v["updates"].as_array() {
            for update in updates {
                if let Some(values) = update["values"].as_array() {
                    for value in values {
                        let val = &value["value"];
                        match value["path"].as_str() {
                            Some(STATE_PATH) => {
                                if val == false {
                                    shutdown()
                                }
                                return Ok("state".to_string());
                            }
                            Some(NIGHT_PATH) => {
                                self.data.night = val.as_u64().unwrap_or(0) as u8;
                                return Ok("night".to_string());
                            }
                            Some(ZOOM_PATH) => {
                                self.data.zoom = val.as_u64().unwrap_or(0) as i32;
                                return Ok("zoom".to_string());
                            }
                            Some(POSITION_PATH) => {
                                self.data.latitude = val["latitude"].as_f64().unwrap_or(0.0);
                                self.data.longitude = val["longitude"].as_f64().unwrap_or(0.0);
                                return Ok("position".to_string());
                            }
                            Some(COG_PATH) => {
                                self.data.cog = val.as_f64().unwrap_or(0.0);
                                return Ok("cog".to_string());
                            }
                            Some(SOG_PATH) => {
                                self.data.sog = val.as_f64().unwrap_or(0.0);
                                return Ok("sog".to_string());
                            }
                            Some(DEPTH_PATH) => {
                                self.data.depth = val.as_f64().unwrap_or(0.0);
                                return Ok("depth".to_string());
                            }
                            Some(WP_DIST_PATH) => {
                                self.data.wp_dist = val.as_f64().unwrap_or(0.0);
                                return Ok("wp_dist".to_string());
                            }
                            Some(WP_ANGLE_PATH) => {
                                self.data.wp_angle = val.as_f64().unwrap_or(0.0);
                                return Ok("wp_angle".to_string());
                            }

                            Some(other_path) => println!("Unknown path: {}", other_path),
                            None => println!("Path is missing or not a string"),
                        }
                    }
                    println!("updates");
                    return Ok("updates".to_string());
                }
            }
        }
        println!("other");
        Ok("other".to_string())
    }

    /// envoit un message update au seveur
    async fn update(
        &mut self,
        path: &str,
        val: Option<Value>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        println!("update : {} ", path);
        let updates = json!({"updates": [
                {
                    "$source":SOURCE,
                    "values":
                        [{
                        "path": path,
                        "value": val,
                        }]
                }]
        });
        let updates_string = updates.to_string();
        self.write.send(updates_string.into()).await?;
        Ok(())
    }

    /// initilaise les valeurs de cet appareil dans le seveur
    pub async fn state_init(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        println!("Initialise state in signalk");
        self.update(STATE_PATH, Some(json!(true))).await?;
        self.update(ZOOM_PATH, Some(json!(11))).await?;
        self.update(NIGHT_PATH, Some(json!(0))).await?;
        Ok(())
    }
}

fn shutdown() {
    let status = Command::new("halt").status();
    match status {
        Ok(stat) if stat.success() => {
            println!("Shutdown command sent successfully.");
        }
        Ok(stat) => {
            eprintln!("Shutdown command failed with exit code: {}", stat);
        }
        Err(e) => {
            eprintln!("Failed to execute the shutdown command: {}", e);
        }
    }
}

async fn wait_for_signalk_connection(url: &str) -> WsStream {
    let mut attempt: u32 = 0;

    loop {
        attempt += 1;
        match connect_async(url).await {
            Ok((ws_stream, response)) => {
                println!(
                    "Connecté à SignalK après {} tentative(s) (status: {})",
                    attempt,
                    response.status()
                );
                return ws_stream;
            }
            Err(WsError::Http(response)) if response.status().as_u16() == 429 => {
                let wait = response
                    .headers()
                    .get("Retry-After")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or_else(|| (2u64.pow(attempt.min(5))).min(60));

                eprintln!("429 recu, attente de {}s (tentative {})", wait, attempt);
                tokio::time::sleep(Duration::from_secs(wait)).await;
            }
            Err(_e) => {
                //~ eprintln!("chec de connexion (tentative {}): {}", attempt, e);
                let delay = Duration::from_secs((attempt.min(10)) as u64);
                tokio::time::sleep(delay).await;
            }
        }
    }
}
