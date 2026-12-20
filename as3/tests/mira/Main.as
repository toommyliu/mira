package mira {
	import flash.display.MovieClip;
	import flash.display.Stage;
	import flash.events.EventDispatcher;
	import flash.external.ExternalInterface;

	import mira.module.AnimationLimiter;

	public class Main extends MovieClip {
		public static var Game:*;
		private static var instance:Main;

		public static function getInstance():Main { return instance; }
		public function getStage():Stage { return stage; }

		public function Main() {
			instance = this;
			var monster:MovieClip = new MovieClip();
			var body:MonsterBody = new MonsterBody();
			monster.fx = new MovieClip();
			monster.addChild(monster.fx);
			monster.addChild(body);
			var avatar:Object = {objData:{}, pMC:{mcChar:{}, fx:new MovieClip()}};
			var queue:Array = [];
			avatar.pMC.spFX = {strl:""};
			avatar.pMC.clearSpFXQueue = function():void { queue.length = 0; };
			var world:Object = {
				strFrame:"A", myAvatar:avatar, avatars:[avatar],
				monsters:[{pMC:monster, dataLeaf:{intState:1, strFrame:"A"}}]
			};
			world.removeAuraFX = function(mc:*, name:String):void {
				mc.fx.removeChildren();
			};
			Game = {stage:stage, sfc:new EventDispatcher(), world:world, litePreference:{data:{}}};
			var limiter:AnimationLimiter = new AnimationLimiter();
			limiter.enabled = true;

			ExternalInterface.addCallback("attack", function(command:String):void {
				var spell:Object = {strl:"Fire", avts:[avatar]};
				if (avatar.pMC.spFX.strl != "") {
					queue.push(spell);
				} else {
					avatar.pMC.spFX = spell;
				}
				body.gotoAndPlay("Attack");
				monster.fx.addChild(new MovieClip());
				avatar.pMC.fx.addChild(new MovieClip());
				var combat:Object = {cmd:command, anims:[{cInf:"m:1"}], a:[{cmd:"aura+"}]};
				Game.sfc.dispatchEvent(new CombatPacket("onExtensionResponse", combat));
			});
			ExternalInterface.addCallback("pendingSpells", function():int {
				return queue.length + (avatar.pMC.spFX.strl == "" ? 0 : 1);
			});
			ExternalInterface.addCallback("effects", function():Array {
				return [body.currentLabel, monster.fx.numChildren > 0, avatar.pMC.fx.numChildren > 0];
			});
			ExternalInterface.addCallback("present", function(visible:Boolean):void {
				limiter.presenting = visible;
			});
			ExternalInterface.addCallback("resume", function():void {
				limiter.enabled = false;
			});
		}
	}
}

import flash.display.MovieClip;
import flash.events.Event;

class CombatPacket extends Event {
	public var params:Object;

	public function CombatPacket(type:String, combat:Object) {
		super(type);
		params = {type:"json", dataObj:combat};
	}
}

class MonsterBody extends MovieClip {
	private var label:String;

	override public function get currentLabel():String {
		return label;
	}

	override public function gotoAndPlay(frame:Object, scene:String = null):void {
		label = String(frame);
	}

	override public function gotoAndStop(frame:Object, scene:String = null):void {
		label = String(frame);
	}
}
