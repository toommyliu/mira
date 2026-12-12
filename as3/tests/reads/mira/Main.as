package mira {
	import flash.display.MovieClip;
	import flash.external.ExternalInterface;

	import mira.game.Bank;
	import mira.game.Inventory;
	import mira.game.Items;
	import mira.game.Quests;
	import mira.game.World;

	public class Main extends MovieClip {
		public static var Game:*;
		public static var resolvePath:Function;
		public static var getInstance:Function;

		public static function sendClientPacket(packet:String, type:String):void {}

		public function Main() {
			ExternalInterface.addCallback("setWorld", function(world:Object):void {
				Game = {world:world, sfc:{isConnected:true}};
			});
			ExternalInterface.addCallback("setQuestWorld", function(world:Object):void {
				Game = {world:world, getQuestValidationString:function(quest:Object):String { return ""; }};
				world.isQuestInProgress = function(id:int):Boolean {
					return world.questTree[id] != null && world.questTree[id].status != null;
				};
				world.getAchievement = function(field:String, bit:int):int { return -1; };
				world.myAvatar = {isItemEquipped:function(id:int):Boolean { return world.equipped == id; }};
			});
			ExternalInterface.addCallback("quests.get", Quests.get);
			ExternalInterface.addCallback("quests.getDropItems", Quests.getDropItems);
			ExternalInterface.addCallback("quests.getEligibility", Quests.getEligibility);
			ExternalInterface.addCallback("quests.completeMax", Quests.completeMax);
			ExternalInterface.addCallback("player.hasAvatar", function():Boolean { return Game.world.myAvatar != null; });
			ExternalInterface.addCallback("player.getReadiness", function():int { return 3; });
			ExternalInterface.addCallback("setCellCodeUnit", function(code:int):void {
				Game.world.monsters[0].dataLeaf.strFrame = String.fromCharCode(code);
			});
			ExternalInterface.addCallback("world.getMonsters", World.getMonsters);
			ExternalInterface.addCallback("player.getCell", function():String { return Game.world.strFrame; });
			ExternalInterface.addCallback("world.findMonsters", World.findMonsters);
			ExternalInterface.addCallback("items.held", Items.held);
			ExternalInterface.addCallback("items.locate", Items.locate);
			ExternalInterface.addCallback("inventory.resolveItemUpdate", Inventory.resolveItemUpdate);
			ExternalInterface.addCallback("inventory.getQuantity", Inventory.getQuantity);
			ExternalInterface.addCallback("inventory.isEquipped", Inventory.isEquipped);
			ExternalInterface.addCallback("inventory.getBoostCandidates", Inventory.getBoostCandidates);
			ExternalInterface.addCallback("bank.getBoostCandidates", Bank.getBoostCandidates);
		}
	}
}
