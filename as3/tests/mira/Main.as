package mira {
	import flash.display.MovieClip;
	import flash.events.Event;
	import flash.events.EventDispatcher;
	import flash.external.ExternalInterface;

	import mira.module.Modules;
	import mira.util.SFSEvent;

	public class Main extends MovieClip {
		public static var Game:*;

		public function Main() {
			var monster:MovieClip = new MovieClip();
			var body:MonsterBody = new MonsterBody();
			monster.fx = new MovieClip();
			monster.addChild(monster.fx);
			monster.addChild(body);
			var avatar:Object = {objData:{}, pMC:{mcChar:{}, fx:new MovieClip()}};
			var world:Object = {
				strFrame:"A", myAvatar:avatar, avatars:[avatar],
				monsters:[{pMC:monster, dataLeaf:{intState:1, strFrame:"A"}}]
			};
			world.removeAuraFX = function(mc:*, name:String):void {
				mc.fx.removeChildren();
			};
			Game = {stage:stage, sfc:new EventDispatcher(), world:world, litePreference:{data:{}}};
			Modules.init();
			stage.addEventListener(Event.ENTER_FRAME, Modules.handleFrame);
			Modules.enable("AnimationLimiter");

			ExternalInterface.addCallback("attack", function(command:String):void {
				body.gotoAndPlay("Attack");
				monster.fx.addChild(new MovieClip());
				avatar.pMC.fx.addChild(new MovieClip());
				var combat:Object = {cmd:command, anims:[{cInf:"m:1"}], a:[{cmd:"aura+"}]};
				Game.sfc.dispatchEvent(new SFSEvent(SFSEvent.onExtensionResponse, {type:"json", dataObj:combat}));
			});
			ExternalInterface.addCallback("effects", function():Array {
				return [body.currentLabel, monster.fx.numChildren > 0, avatar.pMC.fx.numChildren > 0];
			});
			ExternalInterface.addCallback("resume", function():void {
				Modules.disable("AnimationLimiter");
			});
		}
	}
}

import flash.display.MovieClip;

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
