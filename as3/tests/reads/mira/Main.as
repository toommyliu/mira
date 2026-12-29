package mira {
	import flash.display.MovieClip;
	import flash.external.ExternalInterface;

	import mira.game.Bank;
	import mira.game.Inventory;
	import mira.game.Items;
	import mira.game.Player;
	import mira.game.World;

	public class Main extends MovieClip {
		public static var Game:*;
		public static var resolvePath:Function;
		public static var getInstance:Function;

		public static function getConnMcText():String {
			return "null";
		}

		public function Main() {
			ExternalInterface.addCallback("setWorld", function(world:Object):void {
				if (world) {
					var avatar:Object = world.myAvatar || {};
					avatar.dataLeaf ||= {};
					avatar.objData ||= {};
					world.myAvatar = avatar;
				}
				Game = {world:world, sfc:{isConnected:true}};
			});
			ExternalInterface.addCallback("setRestState", function(state:int):void {
				var world:Object = {myAvatar:{dataLeaf:{intState:state}, objData:{}}, rests:0};
				world.rest = function():void { world.rests++; };
				Game = {world:world, sfc:{isConnected:true}};
			});
			ExternalInterface.addCallback("restCount", function():int { return Game.world.rests; });
			ExternalInterface.addCallback("player.rest", Player.rest);
			ExternalInterface.addCallback("setCellCodeUnit", function(code:int):void {
				Game.world.monsters[0].dataLeaf.strFrame = String.fromCharCode(code);
			});
			ExternalInterface.addCallback("world.findMonster", World.findMonster);
			ExternalInterface.addCallback("world.getMonsters", World.getMonsters);
			ExternalInterface.addCallback("world.isActionAvailable", World.isActionAvailable);
			ExternalInterface.addCallback("player.getPosition", Player.getPosition);
			ExternalInterface.addCallback("inventory.getBoostCandidates", Inventory.getBoostCandidates);
			ExternalInterface.addCallback("items.holdings", Items.holdings);
			ExternalInterface.addCallback("bank.getBoostCandidates", Bank.getBoostCandidates);
		}
	}
}
