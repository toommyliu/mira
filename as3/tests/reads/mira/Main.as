package mira {
	import flash.display.MovieClip;
	import flash.external.ExternalInterface;

	import mira.game.Bank;
	import mira.game.Inventory;
	import mira.game.Player;
	import mira.game.World;

	public class Main extends MovieClip {
		public static var Game:*;
		public static var resolvePath:Function;
		public static var getInstance:Function;

		public function Main() {
			ExternalInterface.addCallback("setWorld", function(world:Object):void {
				Game = {world:world};
			});
			ExternalInterface.addCallback("setCellCodeUnit", function(code:int):void {
				Game.world.monsters[0].dataLeaf.strFrame = String.fromCharCode(code);
			});
			ExternalInterface.addCallback("world.getMonsters", World.getMonsters);
			ExternalInterface.addCallback("world.isActionAvailable", World.isActionAvailable);
			ExternalInterface.addCallback("player.getPosition", Player.getPosition);
			ExternalInterface.addCallback("inventory.getBoostCandidates", Inventory.getBoostCandidates);
			ExternalInterface.addCallback("bank.getBoostCandidates", Bank.getBoostCandidates);
		}
	}
}
