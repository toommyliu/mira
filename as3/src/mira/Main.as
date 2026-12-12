package mira {
	import flash.display.Loader;
	import flash.display.LoaderInfo;
	import flash.display.MovieClip;
	import flash.display.Stage;
	import flash.events.Event;
	import flash.events.ProgressEvent;
	import flash.net.URLLoader;
	import flash.net.URLRequest;
	import flash.system.ApplicationDomain;
	import flash.system.Security;
	import flash.text.TextField;
	import flash.utils.getQualifiedClassName;

	import mira.Externalizer;
	import mira.game.Inventory;
	import mira.module.Modules;
	import mira.ui.ChatRecall;
	import mira.ui.CopyMenu;
	import mira.ui.QuestTrackerWheel;
	import mira.util.SFSEvent;

	[BridgeNamespace("flash")]
	public class Main extends MovieClip {
		private static var _instance:Main;

		private static var _gameClass:Class;
		private static var _handler:*;
		private static var _localResponse:Boolean = false;
		private static var _serverPacketLines:Boolean = false;

		private var game:*;
		private var external:Externalizer;

		private var sURL:String = 'https://game.aq.com/game/';
		private var versionUrl:String = (sURL + 'api/data/gameversion');
		private var loginURL:String = (sURL + 'api/login/now');

		private var urlLoader:URLLoader;
		private var loader:Loader;
		private var vars:Object;

		private var stg:Stage;
		private var gameDomain:ApplicationDomain;

		public function Main() {
			Main._instance = this;

			addEventListener(Event.ADDED_TO_STAGE, this.onAddedToStage);
		}

		private function onAddedToStage(ev:Event = null):void {
			removeEventListener(Event.ADDED_TO_STAGE, this.onAddedToStage);

			Security.allowDomain('*');
			this.urlLoader = new URLLoader();
			this.urlLoader.addEventListener(Event.COMPLETE, this.onDataComplete);
			this.urlLoader.load(new URLRequest(this.versionUrl));
		}

		private function onDataComplete(ev:Event):void {
			this.urlLoader.removeEventListener(Event.COMPLETE, this.onDataComplete);
			this.vars = JSON.parse(ev.target.data);

			this.external = new Externalizer();

			this.loader = new Loader();
			this.loader.contentLoaderInfo.addEventListener(ProgressEvent.PROGRESS, this.onProgress);
			this.loader.contentLoaderInfo.addEventListener(Event.COMPLETE, this.onComplete);
			this.loader.load(new URLRequest(this.sURL + 'gamefiles/' + ((this.vars.sFile + '?ver=') + Math.random())));
		}

		private function onProgress(event:ProgressEvent):void {
			var percent:int = event.bytesLoaded / event.bytesTotal * 100;
			this.emitProgress(Math.round(percent));
		}

		private function onComplete(ev:Event):void {
			this.loader.contentLoaderInfo.removeEventListener(ProgressEvent.PROGRESS, this.onProgress);
			this.loader.contentLoaderInfo.removeEventListener(Event.COMPLETE, this.onComplete);

			this.stg = stage;
			this.stg.removeChildAt(0);
			this.game = this.stg.addChild(this.loader.content);

			for (var param:String in root.loaderInfo.parameters) {
				this.game.params[param] = root.loaderInfo.parameters[param];
			}

			this.game.params.vars = this.vars;
			this.game.params.sURL = this.sURL;
			this.game.params.sTitle = this.vars.sTitle;
			this.game.params.sBG = this.vars.sBG;
			this.game.params.isEU = this.vars.isEU;
			this.game.params.loginURL = this.loginURL;

			this.game.sfc.addEventListener(SFSEvent.onDebugMessage, this.onDebugMessage);
			this.game.sfc.addEventListener(SFSEvent.onConnection, this.onConnection);
			this.game.sfc.addEventListener(SFSEvent.onConnectionLost, this.onConnectionLost);
			this.game.sfc.addEventListener(SFSEvent.onExtensionResponse, this.onExtensionResponse);
			this.game.sfc.debug = true;
			this.gameDomain = LoaderInfo(ev.target).applicationDomain;

			this.external.init(this);

			Modules.init();
			this.stg.addEventListener(Event.ENTER_FRAME, Modules.handleFrame);
			CopyMenu.init(this.gameDomain);
			QuestTrackerWheel.init(this.stg);

			this.emitLoaded();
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
			var fields:Array = [format, command is String ? command : null, JSON.stringify(params)];
			if (_localResponse) {
				fields.push(true);
			} else if (command == "addItems" || command == "getDrop") {
				var resolved:String = Inventory.resolveItemUpdate(body);
				if (resolved) {
					fields.push(resolved);
				}
			}
			this.emitExtensionResponse(fields);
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

		public function getGame():* {
			return this.game;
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
			var obj:* = _getObjectS(_instance.game, path);
			return JSON.stringify(obj);
		}

		[BridgeExport]
		public static function getGameObjectS(path:String):String {
			if (_gameClass == null) {
				_gameClass = _instance.gameDomain.getDefinition(getQualifiedClassName(_instance.game)) as Class;
			}
			var obj:* = _getObjectS(_gameClass, path);
			return JSON.stringify(obj);
		}

		[BridgeExport]
		public static function getGameObjectKey(path:String, key:String):String {
			var obj:* = _getObjectS(_instance.game, path);
			var obj2:* = obj[key];
			return (JSON.stringify(obj2));
		}

		[BridgeExport]
		public static function setGameObject(path:String, value:*):void {
			var parts:Array = path.split('.');
			var varName:String = parts.pop();
			var obj:* = _getObjectA(_instance.game, parts);
			obj[varName] = value;
		}

		[BridgeExport]
		public static function setGameObjectKey(path:String, key:String, value:*):void {
			var parts:Array = path.split('.');
			var obj:* = _getObjectA(_instance.game, parts);
			obj[key] = value;
		}

		[BridgeExport]
		public static function getArrayObject(path:String, index:int):String {
			var obj:* = _getObjectS(_instance.game, path);
			return JSON.stringify(obj[index]);
		}

		[BridgeExport]
		public static function setArrayObject(path:String, index:int, value:*):void {
			var obj:* = _getObjectS(_instance.game, path);
			obj[index] = value;
		}

		[BridgeExport]
		public static function callGameFunction(path:String, ...args):String {
			var parts:Array = path.split('.');
			var funcName:String = parts.pop();
			var obj:* = _getObjectA(_instance.game, parts);
			var func:Function = obj[funcName] as Function;
			var result:String;
			var previous:Boolean = _localResponse;
			_localResponse = true;
			try {
				result = JSON.stringify(func.apply(obj, args));
			} finally {
				_localResponse = previous;
			}
			return result;
		}

		[BridgeExport]
		public static function callGameFunction0(path:String):String {
			return callGameFunction(path);
		}

		[BridgeExport]
		public static function selectArrayObjects(path:String, selector:String):String {
			var obj:* = _getObjectS(_instance.game, path);
			if (!(obj is Array)) {
				_instance.external.debug('selectArrayObjects target is not an array');
				return '';
			}
			var array:Array = obj as Array;
			var narray:Array = new Array();
			for (var j:int = 0; j < array.length; j++) {
				narray.push(_getObjectS(array[j], selector));
			}
			return JSON.stringify(narray);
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

		private static function _getObjectS(root:*, path:String):* {
			return _getObjectA(root, path.split('.'));
		}

		private static function _getObjectA(root:*, parts:Array):* {
			return resolvePath(root, parts);
		}

		[BridgeExport]
		public static function isNull(path:String):Boolean {
			try {
				return _getObjectS(_instance.game, path) == null;
			}
			catch (ex:Error) {
			}
			return true;
		}

		[BridgeExport]
		public static function setServerPacketLines(enabled:Boolean):void {
			_serverPacketLines = enabled;
		}

		[BridgeExport]
		public static function sendClientPacket(packet:String, type:String):void {
			if (_handler == null) {
				var cls:Class = Class(_instance.gameDomain.getDefinition('it.gotoandplay.smartfoxserver.handlers.ExtHandler'));
				_handler = new cls(_instance.game.sfc);
			}
			var previous:Boolean = _localResponse;
			_localResponse = true;
			try {
				switch (type) {
					case 'xml':
						xmlReceived(packet);
						break;
					case 'json':
						jsonReceived(packet);
						break;
					case 'str':
						strReceived(packet);
						break;
					default:
						_instance.external.debug('Invalid packet type.');
				}
			} finally {
				_localResponse = previous;
			}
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

		private static function xmlReceived(packet:String):void {
			_handler.handleMessage(new XML(packet), 'xml');
		}

		private static function jsonReceived(packet:String):void {
			_handler.handleMessage(JSON.parse(packet)['b'], 'json');
		}

		private static function strReceived(packet:String):void {
			var array:Array = packet.substr(1, packet.length - 2).split('%');
			_handler.handleMessage(array.splice(1, array.length - 1), 'str');
		}
	}
}
