package mira {
	import flash.display.Loader;
	import flash.display.LoaderInfo;
	import flash.display.MovieClip;
	import flash.display.Stage;
	import flash.events.ErrorEvent;
	import flash.events.Event;
	import flash.events.IOErrorEvent;
	import flash.events.ProgressEvent;
	import flash.events.SecurityErrorEvent;
	import flash.net.URLLoader;
	import flash.net.URLRequest;
	import flash.system.ApplicationDomain;
	import flash.system.Security;
	import flash.text.TextField;
	import flash.utils.getQualifiedClassName;

	import mira.ui.ChatRecall;
	import mira.ui.CopyMenu;
	import mira.ui.QuestTrackerWheel;

	[BridgeNamespace("flash")]
	public class Main extends MovieClip {
		public static const EXTENSION_RESPONSE:String = "onExtensionResponse";
		private static const GAME_URL:String = "https://game.aq.com/game/";
		private static var _instance:Main;
		private static var _serverPacketLines:Boolean = false;
		private static var packetHandler:Object;

		private const external:Externalizer = new Externalizer();
		private var version:Object;
		private var game:*;
		private var stg:Stage;
		private var gameDomain:ApplicationDomain;
		private var gameClass:Class;

		public function Main() {
			_instance = this;
			addEventListener(Event.ADDED_TO_STAGE, requestVersion);
		}

		private function requestVersion(event:Event):void {
			removeEventListener(Event.ADDED_TO_STAGE, requestVersion);
			Security.allowDomain("*");
			var request:URLLoader = new URLLoader();
			request.addEventListener(Event.COMPLETE, loadClient);
			request.addEventListener(IOErrorEvent.IO_ERROR, loadError);
			request.addEventListener(SecurityErrorEvent.SECURITY_ERROR, loadError);
			request.load(new URLRequest(GAME_URL + "api/data/gameversion"));
		}

		private function loadClient(event:Event):void {
			try {
				version = JSON.parse(event.target.data);
			}
			catch (error:Error) {
				emitLoadFailed("Invalid game version: " + error.message);
				return;
			}
			var file:String = version && "sFile" in version ? version.sFile as String : null;
			if (!file || !/^[^\/\\?#]+\.swf$/i.test(file)) {
				emitLoadFailed("Invalid game version: missing or invalid sFile.");
				return;
			}
			var client:Loader = new Loader();
			var info:LoaderInfo = client.contentLoaderInfo;
			info.addEventListener(Event.COMPLETE, startClient);
			info.addEventListener(IOErrorEvent.IO_ERROR, loadError);
			info.addEventListener(SecurityErrorEvent.SECURITY_ERROR, loadError);
			info.addEventListener(ProgressEvent.PROGRESS, reportProgress);
			client.load(new URLRequest(GAME_URL + "gamefiles/" + encodeURIComponent(file) + "?ver=" + Math.random()));
		}

		private function loadError(event:ErrorEvent):void {
			var resource:String = event.currentTarget is URLLoader ? "game version" : version.sFile;
			emitLoadFailed("Could not load " + resource + ": " + event.text);
		}

		private function reportProgress(event:ProgressEvent):void {
			emitProgress(int(100 * event.bytesLoaded / event.bytesTotal));
		}

		private function startClient(event:Event):void {
			var info:LoaderInfo = event.currentTarget as LoaderInfo;
			info.removeEventListener(ProgressEvent.PROGRESS, reportProgress);
			info.removeEventListener(Event.COMPLETE, startClient);
			info.removeEventListener(IOErrorEvent.IO_ERROR, loadError);
			info.removeEventListener(SecurityErrorEvent.SECURITY_ERROR, loadError);
			try {
				initializeClient(info);
			}
			catch (error:Error) {
				emitLoadFailed("Could not start " + version.sFile + ": " + error.message);
			}
		}

		private function initializeClient(info:LoaderInfo):void {
			gameDomain = info.applicationDomain;
			var parameters:Object = loaderInfo.parameters;
			game = info.content;
			var config:Object = game.params;
			for (var key:String in parameters) {
				config[key] = parameters[key];
			}
			config.vars = version;
			config.sURL = GAME_URL;
			config.loginURL = GAME_URL + "api/login/now";
			config.sTitle = version.sTitle;
			config.sBG = version.sBG;
			config.isEU = version.isEU;

			stg = stage;
			stg.removeChild(this);
			stg.addChild(game);

			var connection:Object = game.sfc;
			connection.addEventListener("onConnection", onConnection);
			connection.addEventListener("onConnectionLost", onConnectionLost);
			connection.addEventListener(EXTENSION_RESPONSE, onExtensionResponse);
			connection.addEventListener("onDebugMessage", onDebugMessage);
			connection.debug = true;

			external.init();
			CopyMenu.init(gameDomain);
			QuestTrackerWheel.init(stg);
			emitLoaded();
		}

		private function onConnection(evt:*):void {
			if (evt.params.success) {
				this.emitConnection('OnConnection');
				this.emitDebug('Connected to SmartFoxServer.');
			}
			else {
				this.emitConnection('OnConnectionFailed');
				this.emitDebug('Failed to connect to SmartFoxServer.');
			}
		}

		private function onConnectionLost(evt:*):void {
			ChatRecall.clear();
			this.emitConnection('OnConnectionLost');
			this.emitDebug('Connection to SmartFoxServer lost.');
		}

		private function onExtensionResponse(packet:*):void {
			var params:Object = packet.params;
			var format:String = params.type;
			var body:* = params.dataObj;
			var command:*;
			if (format == "str" && body is Array) {
				command = body[0];
			} else if (format == "json" && body != null && body.hasOwnProperty("cmd")) {
				command = body.cmd;
			}
			if (command == "ct") {
				this.dropUncastSpellEffects();
			}
			this.emitExtensionResponse([format, command is String ? command : null, JSON.stringify(params)]);
		}

		// Game.doAnim queues the attack's spell effect before AvatarMC.queueAnim, which returns early
		// under bDisSelfMAnim. Only the skipped animation's frame script casts and drains the queue.
		private function dropUncastSpellEffects():void {
			if (!this.game.litePreference.data.bDisSelfMAnim) {
				return;
			}

			var me:* = this.game.world ? this.game.world.myAvatar : null;
			if (me && me.pMC) {
				me.pMC.clearSpFXQueue();
			}
		}

		private function onDebugMessage(packet:*):void {
			var message:String = packet.params.message;
			if (!_serverPacketLines && message.lastIndexOf("[ RECEIVED ]", 0) == 0) {
				return;
			}
			this.emitSmartFoxDebug(message);
		}

		[BridgeEvent("onProgress")]
		public function emitProgress(percent:int):void {
			this.external.call("onProgress", percent);
		}

		[BridgeEvent("onConnection")]
		public function emitConnection(status:String):void {
			this.external.call("onConnection", status);
		}

		[BridgeEvent("onDebug")]
		public function emitDebug(message:String):void {
			this.external.call("onDebug", message);
		}

		[BridgeEvent("onExtensionResponse")]
		[BridgeRustType("packet: Response")]
		public function emitExtensionResponse(packet:Array):void {
			this.external.call("onExtensionResponse", packet);
		}

		[BridgeEvent("onLoadFailed")]
		public function emitLoadFailed(message:String):void {
			this.external.call("onLoadFailed", message);
		}

		[BridgeEvent("onLoaded")]
		public function emitLoaded():void {
			this.external.call("onLoaded");
		}

		[BridgeEvent("onSmartFoxDebug")]
		public function emitSmartFoxDebug(line:String):void {
			this.external.call("onSmartFoxDebug", line);
		}

		[BridgeIgnore]
		public static function getInstance():Main {
			return _instance;
		}

		public static function get Game():* {
			return _instance == null ? null : _instance.game;
		}

		public function getExternal():Externalizer {
			return this.external;
		}

		public function getGameDomain():ApplicationDomain {
			return this.gameDomain;
		}

		public function getStage():Stage {
			return this.stg;
		}

		[BridgeExport]
		public static function getGameObject(path:String):String {
			return JSON.stringify(resolvePath(Game, path.split(".")));
		}

		[BridgeExport]
		public static function getGameObjectS(path:String):String {
			if (!_instance.gameClass) {
				var typeName:String = getQualifiedClassName(Game);
				_instance.gameClass = _instance.gameDomain.getDefinition(typeName) as Class;
			}
			return JSON.stringify(resolvePath(_instance.gameClass, path.split(".")));
		}

		[BridgeExport]
		public static function getGameObjectKey(path:String, key:String):String {
			return JSON.stringify(resolvePath(Game, path.split("."))[key]);
		}

		[BridgeExport]
		public static function setGameObject(path:String, value:*):void {
			var fields:Array = path.split(".");
			var last:String = fields.pop();
			resolvePath(Game, fields)[last] = value;
		}

		[BridgeExport]
		public static function setGameObjectKey(path:String, key:String, value:*):void {
			resolvePath(Game, path.split("."))[key] = value;
		}

		[BridgeExport]
		public static function getArrayObject(path:String, index:int):String {
			return JSON.stringify(resolvePath(Game, path.split("."))[index]);
		}

		[BridgeExport]
		public static function setArrayObject(path:String, index:int, value:*):void {
			resolvePath(Game, path.split("."))[index] = value;
		}

		[BridgeExport]
		public static function callGameFunction(path:String, ...args):String {
			var fields:Array = path.split(".");
			var method:String = fields.pop();
			var receiver:* = resolvePath(Game, fields);
			return JSON.stringify(receiver[method].apply(receiver, args));
		}

		[BridgeExport]
		public static function callGameFunction0(path:String):String {
			return callGameFunction(path);
		}

		[BridgeExport]
		public static function selectArrayObjects(path:String, selector:String):String {
			var source:Array = resolvePath(Game, path.split(".")) as Array;
			if (!source) {
				_instance.emitDebug("selectArrayObjects target is not an array");
				return "";
			}
			var fields:Array = selector.split(".");
			var values:Array = new Array(source.length);
			for (var i:int = 0; i < source.length; ++i) {
				values[i] = resolvePath(source[i], fields);
			}
			return JSON.stringify(values);
		}

		[BridgeIgnore]
		public static function resolvePath(root:*, parts:Array, nullOnMissing:Boolean = false):* {
			try {
				var obj:* = root;
				for (var i:int = 0; i < parts.length; i++) {
					if (nullOnMissing && obj == null) {
						return null;
					}
					obj = obj[parts[i]];
				}
				return obj;
			}
			catch (e:Error) {
				if (nullOnMissing) {
					return null;
				}
				throw e;
			}
		}

		[BridgeExport]
		public static function isNull(path:String):Boolean {
			return resolvePath(Game, path.split("."), true) == null;
		}

		[BridgeExport]
		public static function setServerPacketLines(enabled:Boolean):void {
			_serverPacketLines = enabled;
		}

		[BridgeExport]
		public static function sendClientPacket(packet:String, type:String):void {
			var body:*;
			switch (type) {
				case "json":
					body = JSON.parse(packet).b;
					break;
				case "str":
					body = packet.slice(1, -1).split("%").slice(1);
					break;
				case "xml":
					body = new XML(packet);
					break;
				default:
					_instance.emitDebug("Invalid packet type.");
					return;
			}
			if (!packetHandler) {
				var handlerType:Class = _instance.gameDomain.getDefinition("it.gotoandplay.smartfoxserver.handlers.ExtHandler") as Class;
				packetHandler = new handlerType(Game.sfc);
			}
			packetHandler.handleMessage(body, type);
		}

		[BridgeExport]
		public static function isConnMcBackButtonVisible():Boolean {
			return _instance.game.mcConnDetail.btnBack.visible && _instance.game.mcConnDetail.stage != null;
		}

		[BridgeExport]
		public static function getConnMcText():String {
			return _instance.game.mcConnDetail.stage == null ? "null" : _instance.game.mcConnDetail.txtDetail.text;
		}

		[BridgeExport]
		public static function hideConnMc():void {
			_instance.game.mcConnDetail.hideConn();
		}

		[BridgeExport]
		public static function isTextFieldFocused():Boolean {
			var game:* = Main.Game;

			try {
				return game.stage.focus is TextField;
			}
			catch (e:Error) {
				return false;
			}

			return false;
		}
	}
}
