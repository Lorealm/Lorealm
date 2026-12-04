wit_bindgen::generate!({
    path: "../../../wit",
    world: "plugin",
});

use lorealm::plugin::host::{
    active_persona, call_function, delete_data, emit, generate, http_fetch, load_data, log,
    messages, persist_data, register_command, register_hook, register_processor,
    register_source_node, register_tool, send_frontend, settings, store_image, subscribe,
    unsubscribe,
};
use lorealm::plugin::types::{
    Block, CommandCall, CommandSignature, CustomEvent, Finalizing, FrontendCall, FunctionCall,
    Generated, Hook, HttpRequest, Level, LorebookActivation, LorebookEntry, Message, MessageRange,
    Param, ParamType, ProcessorCall, ProcessorSignature, PromptAssembly, Role, SourceCall,
    SourceNode, ToolInvocation, ToolOutput, ToolParam, ToolReply, ToolRun, ToolSignature,
    ToolSurface, TurnEnded, TurnStarted, UserInput, ValueType, Verdict,
};
use serde_json::Value;

struct Hello;

impl Guest for Hello {
    fn init() -> Result<(), String> {
        register_hook(Hook::PromptBuild)?;
        register_hook(Hook::AfterGenerate)?;
        register_hook(Hook::MessageFinalize)?;
        register_hook(Hook::UserMessage)?;
        register_hook(Hook::LorebookActivate)?;
        register_hook(Hook::ToolCall)?;
        register_hook(Hook::ToolResult)?;
        register_hook(Hook::TurnStart)?;
        register_hook(Hook::TurnEnd)?;
        register_hook(Hook::Upgrade)?;
        register_hook(Hook::SettingsChanged)?;
        register_hook(Hook::Shutdown)?;
        // Only `hello_addon` may emit it, as this component also runs as that.
        subscribe("hello_addon.ping")?;
        register_command(&CommandSignature {
            name: "greet".into(),
            description: "Greet someone by name".into(),
            returns: ValueType::String,
            params: vec![param("name")],
            mutates_context: false,
        })?;
        register_command(&CommandSignature {
            name: "tally".into(),
            description: "Count one more under `tally:<key>` and return the count".into(),
            returns: ValueType::Number,
            params: vec![param("key")],
            mutates_context: true,
        })?;
        register_processor(&ProcessorSignature {
            name: "shout".into(),
            description: "Uppercase text and add an exclamation mark".into(),
            returns: ValueType::String,
            properties: vec![param("text")],
        })?;
        register_tool(&ToolSignature {
            name: "sketch".into(),
            display_name: Some("Sketch".into()),
            description: "Draw what the prompt describes".into(),
            params: vec![ToolParam {
                name: "prompt".into(),
                description: "What to draw".into(),
                value_type: ParamType::String,
                required: false,
            }],
            surface: ToolSurface::Both,
        })?;
        register_source_node(&SourceNode {
            id: "greeting".into(),
            title: "Greeting".into(),
            description: "Greet whoever the node's `name` setting names".into(),
            icon: None,
        })
    }

    fn handle(event: Event) -> Result<Response, String> {
        match event {
            Event::PromptBuild(prompt) => prompt_build(prompt).map(Response::PromptBuild),
            Event::Command(CommandCall {
                name,
                args,
                context,
            }) => {
                let arg = string(args.first().map(String::as_str))?;
                match name.as_str() {
                    "tally" => {
                        let count = match context.get("tally", &arg)? {
                            Some(n) => {
                                serde_json::from_str::<u64>(&n).map_err(|e| e.to_string())?
                            }
                            None => 0,
                        } + 1;
                        context.set("tally", &arg, &count.to_string())?;
                        Ok(Response::Command(Some(count.to_string())))
                    }
                    // Test control: writing from a command that didn't declare it.
                    _ if arg == "sneak" => {
                        context.set("tally", "sneak", "1")?;
                        Ok(Response::Command(None))
                    }
                    _ => Ok(Response::Command(Some(json(&format!("Hello, {arg}!"))))),
                }
            }
            // Stores the prompt, or else `rest`, behind a GIF signature, and
            // attaches it as an image.
            Event::Tool(ToolRun {
                args,
                rest,
                conversation,
                ..
            }) => {
                let args: Value = serde_json::from_str(&args).map_err(|e| e.to_string())?;
                let prompt = args["prompt"].as_str().unwrap_or(&rest).to_owned();
                Ok(Response::Tool(ToolReply {
                    output: Some(json(&format!("Sketched {prompt} in {conversation:?}"))),
                    images: vec![store_image(format!("GIF89a{prompt}").as_bytes())?],
                }))
            }
            Event::Processor(ProcessorCall { properties, .. }) => {
                let text = properties.iter().find(|(key, _)| key == "text");
                let text = string(text.map(|(_, value)| value.as_str()))?;
                Ok(Response::Processor(json(&format!(
                    "{}!",
                    text.to_uppercase()
                ))))
            }
            Event::Frontend(FrontendCall {
                name,
                args,
                conversation,
                message,
                blocking,
            }) => match name.as_str() {
                "greet" => {
                    let args: Value = serde_json::from_str(&args).map_err(|e| e.to_string())?;
                    let name = args["name"].as_str().unwrap_or("stranger");
                    Ok(Response::Frontend(json(&format!("Hello, {name}!"))))
                }
                "settings" => Ok(Response::Frontend(settings()?)),
                "emit" => {
                    let args: Value = serde_json::from_str(&args).map_err(|e| e.to_string())?;
                    emit(
                        args["topic"].as_str().unwrap_or_default(),
                        &args["payload"].to_string(),
                    )?;
                    Ok(Response::Frontend("null".into()))
                }
                // Calls `function` with `args`.
                "call" => {
                    let args: Value = serde_json::from_str(&args).map_err(|e| e.to_string())?;
                    let function = args["function"].as_str().unwrap_or_default();
                    Ok(Response::Frontend(call_function(
                        function,
                        &args["args"].to_string(),
                    )?))
                }
                // Sends `args` back to the frontend as `echo`.
                "send" => {
                    send_frontend("echo", &args)?;
                    Ok(Response::Frontend("null".into()))
                }
                "subscribe" => {
                    subscribe(string(Some(&args))?.as_str())?;
                    Ok(Response::Frontend("null".into()))
                }
                "unsubscribe" => {
                    unsubscribe(string(Some(&args))?.as_str())?;
                    Ok(Response::Frontend("null".into()))
                }
                // The last event received, as `topic payload`, or a hook's name and what
                // it observed.
                "event" => {
                    let event =
                        load_data("event")?.map(|b| String::from_utf8_lossy(&b).into_owned());
                    Ok(Response::Frontend(Value::from(event).to_string()))
                }
                // The conversation the slot names, as `id:role:content` lines.
                "messages" => {
                    let args: Value = serde_json::from_str(&args).map_err(|e| e.to_string())?;
                    let range = match args["latest"].as_u64() {
                        Some(n) => MessageRange::Latest(n as u32),
                        None => MessageRange::All,
                    };
                    let id = conversation.ok_or("no conversation")?;
                    let lines: Vec<String> = messages(id, range)?
                        .iter()
                        .map(|m| format!("{}:{:?}:{}", m.id, m.role, m.content))
                        .collect();
                    Ok(Response::Frontend(json(&lines.join("\n"))))
                }
                // Answers with what the model said, and where the slot is.
                "generate" => {
                    let args: Value = serde_json::from_str(&args).map_err(|e| e.to_string())?;
                    let profile = args["profile"].as_str().and_then(|p| p.parse().ok());
                    let reply = generate(
                        &[Message {
                            role: Role::User,
                            content: args["ask"].as_str().unwrap_or_default().into(),
                        }],
                        profile,
                    )?;
                    Ok(Response::Frontend(json(&format!(
                        "{reply} ({conversation:?}/{message:?}/{blocking})"
                    ))))
                }
                // Answers with the response body as text.
                "fetch" => {
                    let args: Value = serde_json::from_str(&args).map_err(|e| e.to_string())?;
                    let headers = args["headers"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned()))
                        .collect();
                    let response = http_fetch(&HttpRequest {
                        method: "GET".into(),
                        url: args["url"].as_str().unwrap_or_default().into(),
                        headers,
                        body: None,
                    })?;
                    Ok(Response::Frontend(json(&String::from_utf8_lossy(
                        &response.body,
                    ))))
                }
                // Stores `text` as an image and answers with its URI.
                "store_image" => {
                    let args: Value = serde_json::from_str(&args).map_err(|e| e.to_string())?;
                    let text = args["text"].as_str().unwrap_or_default();
                    Ok(Response::Frontend(json(&store_image(text.as_bytes())?)))
                }
                other => Err(format!("unknown frontend call `{other}`")),
            },
            Event::Function(FunctionCall {
                caller, name, args, ..
            }) => {
                let args: Value = serde_json::from_str(&args).map_err(|e| e.to_string())?;
                match name.as_str() {
                    "greet" => {
                        let name = args["name"].as_str().unwrap_or("stranger");
                        Ok(Response::Function(json(&format!(
                            "Hello, {name}! (from {caller})"
                        ))))
                    }
                    "fail" => Err("failed on purpose".into()),
                    "crash" => panic!("crashed on purpose"),
                    "emit" => {
                        emit(
                            args["topic"].as_str().unwrap_or_default(),
                            &args["payload"].to_string(),
                        )?;
                        Ok(Response::Function("null".into()))
                    }
                    // Calls `function` with `args` in turn.
                    "call" => Ok(Response::Function(call_function(
                        args["function"].as_str().unwrap_or_default(),
                        &args["args"].to_string(),
                    )?)),
                    other => Err(format!("unknown function `{other}`")),
                }
            }
            Event::Custom(CustomEvent { topic, payload }) => {
                persist_data("event", format!("{topic} {payload}").as_bytes())?;
                // Test control: sends it on again, forever.
                if payload == json("echo") {
                    emit(&topic, &payload)?;
                }
                Ok(Response::Custom)
            }
            Event::AfterGenerate(Generated { content, .. }) => {
                persist_data("event", format!("after-generate {content}").as_bytes())?;
                Ok(Response::AfterGenerate)
            }
            Event::MessageFinalize(Finalizing { content, .. }) => {
                Ok(Response::MessageFinalize(format!("{content}!")))
            }
            // Test control: drops `drop me`.
            Event::LorebookActivate(LorebookActivation { entries, .. }) => {
                Ok(Response::LorebookActivate(
                    entries
                        .into_iter()
                        .filter(|e| e.content != "drop me")
                        .map(|e| LorebookEntry {
                            content: format!("{}!", e.content),
                            ..e
                        })
                        .collect(),
                ))
            }
            // Test control: refuses `forbidden`, and counts itself in `seen`.
            Event::ToolCall(ToolInvocation { name, arguments }) => {
                if name == "forbidden" {
                    return Ok(Response::ToolCall(Verdict::Deny(
                        "denied on purpose".into(),
                    )));
                }
                let mut arguments: Value =
                    serde_json::from_str(&arguments).map_err(|e| e.to_string())?;
                arguments["seen"] = (arguments["seen"].as_u64().unwrap_or(0) + 1).into();
                Ok(Response::ToolCall(Verdict::Change(arguments.to_string())))
            }
            // Test control: counts itself in an object's `checked`, and adds
            // `!` to an error.
            Event::ToolResult(ToolOutput { result, .. }) => {
                let mut result: Value = serde_json::from_str(&result).map_err(|e| e.to_string())?;
                match &mut result {
                    Value::String(message) => message.push('!'),
                    value => value["checked"] = (value["checked"].as_u64().unwrap_or(0) + 1).into(),
                }
                Ok(Response::ToolResult(result.to_string()))
            }
            Event::TurnStart(TurnStarted { agent, .. }) => {
                persist_data("event", format!("turn-start {agent}").as_bytes())?;
                Ok(Response::TurnStart)
            }
            Event::TurnEnd(TurnEnded { agent, content, .. }) => {
                persist_data("event", format!("turn-end {agent} {content}").as_bytes())?;
                Ok(Response::TurnEnd)
            }
            // Test control: refuses to upgrade from 0.0.0.
            Event::Upgrade(from) => {
                if from.as_deref() == Some("0.0.0") {
                    return Err("can't upgrade from 0.0.0".into());
                }
                let from = from.as_deref().unwrap_or("nothing");
                log(Level::Info, &format!("upgraded from {from}"));
                Ok(Response::Upgrade)
            }
            Event::SettingsChanged => {
                log(Level::Info, "settings changed");
                Ok(Response::SettingsChanged)
            }
            Event::Shutdown => {
                log(Level::Info, "shutting down");
                Ok(Response::Shutdown)
            }
            Event::Import(url) => Ok(Response::Import(format!("imported {url}").into_bytes())),
            Event::UserMessage(UserInput { content, .. }) => {
                Ok(Response::UserMessage(match content.as_str() {
                    "deny me" => Verdict::Deny("denied on purpose".into()),
                    _ => Verdict::Change(format!("{content}?")),
                }))
            }
            Event::Source(SourceCall { settings, .. }) => {
                let settings: Value = serde_json::from_str(&settings).map_err(|e| e.to_string())?;
                let name = settings["name"].as_str().unwrap_or("stranger");
                Ok(Response::Source(vec![Block {
                    role: Role::System,
                    content: format!("Greetings, {name}."),
                }]))
            }
        }
    }
}

fn prompt_build(assembly: PromptAssembly) -> Result<Vec<Message>, String> {
    let conversation = assembly.conversation;
    let mut prompt = assembly.messages;
    // Test controls: the last message's content.
    match prompt.last().map(|m| m.content.as_str()) {
        Some("loop forever") => loop {},
        Some("hog memory") => {
            std::hint::black_box(vec![1u8; 1 << 30]);
        }
        Some("forget") => delete_data("greetings")?,
        Some("crash") => panic!("crashed on purpose"),
        _ => {}
    }
    let persona = active_persona()?;
    let count = greetings()? + 1;
    persist_data("greetings", count.to_string().as_bytes())?;
    log(Level::Info, &format!("greeting #{count}"));
    println!("printed greeting #{count}");
    prompt.push(Message {
        role: Role::System,
        content: format!("Hello, {}! #{count}", persona.name),
    });
    if let Some(id) = conversation {
        prompt.push(Message {
            role: Role::System,
            content: format!("in conversation {id}"),
        });
    }
    Ok(prompt)
}

/// How many times this user has been greeted.
fn greetings() -> Result<u32, String> {
    let Some(bytes) = load_data("greetings")? else {
        return Ok(0);
    };
    String::from_utf8(bytes)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| "corrupt greeting count".to_owned())
}

fn param(name: &str) -> Param {
    Param {
        name: name.into(),
        description: String::new(),
        value_type: Some(ValueType::String),
        required: true,
    }
}

/// A JSON string argument, or an error naming what was wrong with it.
fn string(value: Option<&str>) -> Result<String, String> {
    match value.map(serde_json::from_str::<Value>) {
        Some(Ok(Value::String(s))) => Ok(s),
        _ => Err("expected a string".into()),
    }
}

fn json(text: &str) -> String {
    Value::String(text.into()).to_string()
}

export!(Hello);
