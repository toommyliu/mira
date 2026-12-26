package mira.game {
  import mira.Main;
  import flash.display.Stage;
  import flash.events.MouseEvent;
  import flash.utils.getTimer;

  [BridgeNamespace("quests")]
  public class Quests {
    private static const REWARD_GROUPS:Array = ["itemsS", "itemsC", "itemsR", "itemsrand"];
    private static const REWARD_KINDS:Array = ["guaranteed", "choice", "roll", "random"];
    private static const MAX_TURN_INS:int = 250;
    private static const LOAD_SPACING:int = 1500;
    // World.updateValue stores a slot as one base-36 digit and writes 0 for any other value.
    private static const MAX_SLOT_VALUE:int = 35;

    private static var lastLoad:int = -LOAD_SPACING;
    private static var watchers:int = 0;
    private static const accepted:Vector.<int> = new Vector.<int>();

    private static function find(questId:int):Object {
      return Main.Game.world.questTree[questId];
    }

    private static function cadence(quest:Object):String {
      if (quest.sField == null) {
        return "none";
      }

      return quest.sField == "im0" ? "monthly" : quest.sField == "iw0" ? "weekly" : "daily";
    }

    private static function record(quest:Object):Object {
      if (quest.iSlot == null || int(quest.iSlot) < 0 || int(quest.iValue) < 1) {
        return null;
      }

      return {slot: int(quest.iSlot), value: int(quest.iValue)};
    }

    private static function requirements(quest:Object):Array {
      var rows:Array = [];
      for each (var need:Object in quest.turnin) {
        var item:Object = quest.oItems ? quest.oItems[need.ItemID] : null;
        rows.push({itemId: need.ItemID, name: item ? item.sName : null, quantity: need.iQty});
      }

      return rows;
    }

    // Mirrors how the client's quest window labels each reward and its chance.
    private static function rewards(quest:Object):Array {
      var rows:Array = [];
      for (var index:int = 0; index < REWARD_GROUPS.length; index++) {
        var group:Object = quest.oRewards ? quest.oRewards[REWARD_GROUPS[index]] : null;
        var items:Array = [];
        for each (var item:Object in group) {
          items.push(item);
        }

        for each (item in items) {
          var chance:Number = 100;
          if (REWARD_GROUPS[index] == "itemsrand") {
            chance = 100 / items.length;
          }
          else {
            for each (var rate:Object in quest.reward) {
              if (rate.ItemID == item.ItemID && rate.iQty == item.iQty) {
                chance = Number(rate.iRate);
              }
            }
          }

          rows.push({
            itemId: item.ItemID,
            name: item.sName,
            quantity: item.iQty,
            maxStack: item.iStk,
            kind: REWARD_KINDS[index],
            dropChance: chance
          });
        }
      }

      return rows;
    }

    [BridgeIgnore]
    public static function row(quest:Object):Object {
      var kept:Object = record(quest);
      return {
        id: quest.QuestID,
        name: quest.sName,
        status: status(quest),
        cadence: cadence(quest),
        once: quest.bOnce == 1,
        slot: kept ? kept.slot : null,
        value: kept ? kept.value : null,
        requirements: requirements(quest),
        rewards: rewards(quest)
      };
    }

    // Mirrors the quest window's accept button and the quests its list hides, without message boxes.
    private static function canAccept(quest:Object):Boolean {
      var world:Object = Main.Game.world;
      if (quest.bOnce == 1 && (quest.iSlot < 0 || world.getQuestValue(quest.iSlot) >= quest.iValue)) {
        return false;
      }

      if (quest.hasOwnProperty("sMeta") && String(quest.sMeta).indexOf("EmailConfirm") != -1 && world.myAvatar.objData.intActivationFlag < 5) {
        return false;
      }

      return Main.Game.getQuestValidationString(quest) == "";
    }

    // World.maximumQuestTurnIns, without the message box it shows for equipped items.
    private static function turnInsHeld(quest:Object):int {
      var world:Object = Main.Game.world;
      var most:int = -1;
      for each (var need:Object in quest.turnin) {
        var held:Object = world.invTree[need.ItemID];
        if (!held || int(held.iQty) < int(need.iQty) || world.myAvatar.isItemEquipped(need.ItemID)) {
          return 0;
        }

        var times:int = Math.floor(int(held.iQty) / int(need.iQty));
        if (most == -1 || times < most) {
          most = times;
        }
      }

      return Math.min(most, MAX_TURN_INS);
    }

    // The quest window offers more than one turn-in only for repeatable quests.
    private static function maxTurnIns(quest:Object):int {
      var held:int = turnInsHeld(quest);
      if (held == 0) {
        return 0;
      }

      return quest.sField == null && quest.bOnce != 1 && held > 1 ? held : 1;
    }

    // World.coolDown posts a chat warning when the action is not ready yet, so it is only called once it is.
    private static function ready(action:String):Boolean {
      return World.isActionAvailable(action) && Main.Game.world.coolDown(action);
    }

    [BridgeExport]
    public static function get(questId:int):Object {
      var quest:Object = find(questId);
      return quest ? row(quest) : null;
    }

    [BridgeExport]
    public static function getPresence(questIds:Array):Array {
      var tree:Object = Main.Game.world.questTree;
      var present:Array = [];
      for (var index:int = 0; index < questIds.length; index++) {
        present.push(Boolean(tree[questIds[index]]));
      }
      return present;
    }

    private static function hasPositiveId(id:*):Boolean {
      return id is Number && id > 0 && id == int(id);
    }

    [BridgeExport]
    public static function getDropNames(questIds:Array, includeRewards:Boolean, includeRequirements:Boolean):Array {
      var names:Array = [];
      var name:*;
      for (var index:int = 0; index < questIds.length; index++) {
        var quest:Object = find(questIds[index]);
        if (!quest || !hasPositiveId(quest.QuestID)) {
          continue;
        }
        if (includeRewards && quest.oRewards) {
          for (var group:int = 0; group < REWARD_GROUPS.length; group++) {
            for each (var reward:Object in quest.oRewards[REWARD_GROUPS[group]]) {
              if (hasPositiveId(reward.ItemID)) {
                name = reward.sName;
                names.push(name is String ? name : "");
              }
            }
          }
        }
        if (includeRequirements) {
          for each (var need:Object in quest.turnin) {
            if (hasPositiveId(need.ItemID)) {
              var item:Object = quest.oItems ? quest.oItems[need.ItemID] : null;
              name = item ? item.sName : null;
              names.push(name is String ? name : "");
            }
          }
        }
      }
      return names;
    }

    private static function needsRewardChoice(quest:Object):Boolean {
      if (hasPositiveId(quest.QuestID) && quest.oRewards) {
        for each (var item:Object in quest.oRewards.itemsC) {
          if (hasPositiveId(item.ItemID)) {
            return true;
          }
        }
      }
      return false;
    }

    [BridgeExport]
    public static function getEligibility(questIds:Array):Array {
      var actions:Array = [];
      if (!Player.hasAvatar()) {
        return actions;
      }
      for (var index:int = 0; index < questIds.length; index++) {
        var id:int = questIds[index];
        var quest:Object = find(id);
        if (!quest) {
          actions.push({id: id, action: "load"});
        }
        else if (inProgress(id)) {
          if (maxTurnIns(quest) > 0) {
            actions.push({id: id, action: "complete", needsChoice: needsRewardChoice(quest)});
          }
        }
        else if (canAccept(quest)) {
          actions.push({id: id, action: "accept"});
        }
      }
      return actions;
    }

    [BridgeExport]
    public static function getAccepted():Array {
      if (!Player.hasAvatar()) {
        return [];
      }
      var rows:Array = [];
      for each (var quest:Object in Main.Game.world.questTree) {
        if (quest && quest.status != null) {
          rows.push(row(quest));
        }
      }

      return rows;
    }

    [BridgeExport]
    public static function getLoaded():Array {
      var rows:Array = [];
      accepted.length = 0;
      for each (var quest:Object in Main.Game.world.questTree) {
        if (quest) {
          var entry:Object = row(quest);
          rows.push(entry);
          if (entry.status == "inProgress") {
            accepted.push(entry.id);
          }
        }
      }

      return rows;
    }

    // Abandon sends no packet. The quest window uses click and the confirmation popup uses mouseUp.
    [BridgeExport]
    public static function watchStatus(enabled:Boolean):void {
      var stage:Stage = Main.getInstance().getStage();
      if (enabled) {
        if (++watchers == 1) {
          stage.addEventListener(MouseEvent.CLICK, checkStatus);
          stage.addEventListener(MouseEvent.MOUSE_UP, checkStatus);
          checkStatus();
        }
      }
      else if (watchers > 0 && --watchers == 0) {
        stage.removeEventListener(MouseEvent.CLICK, checkStatus);
        stage.removeEventListener(MouseEvent.MOUSE_UP, checkStatus);
      }
    }

    private static function checkStatus(event:MouseEvent = null):void {
      if (!watchers || !accepted.length || !Main.Game.world) {
        return;
      }
      var tree:Object = Main.Game.world.questTree;
      if (!tree) {
        return;
      }
      for each (var id:int in accepted) {
        var quest:Object = tree[id];
        if (!quest || quest.status == null) {
          accepted.length = 0;
          Main.getInstance().emitQuestStatusChanged();
          return;
        }
      }
    }

    private static function status(quest:Object):String {
      var world:Object = Main.Game.world;
      if (world.isQuestInProgress(quest.QuestID)) {
        return "inProgress";
      }

      if (quest.bOnce == 1 && quest.iSlot >= 0 && world.getQuestValue(quest.iSlot) >= quest.iValue) {
        return "done";
      }

      if (waitingForReset(quest)) {
        return "waitingForReset";
      }

      return canAccept(quest) ? "available" : "locked";
    }

    private static function waitingForReset(quest:Object):Boolean {
      return quest.sField != null && Main.Game.world.getAchievement(quest.sField, quest.iIndex) == 1;
    }

    [BridgeExport]
    public static function getHistory(questId:int):Object {
      var quest:Object = find(questId);
      if (!quest) {
        return null;
      }

      var world:Object = Main.Game.world;
      var kept:Object = record(quest);
      return {
        completed: kept != null && world.getQuestValue(kept.slot) >= kept.value,
        onCooldown: waitingForReset(quest)
      };
    }

    [BridgeExport]
    public static function fakeComplete(questId:int):Boolean {
      var quest:Object = find(questId);
      var kept:Object = quest ? record(quest) : null;
      if (!kept || kept.value > MAX_SLOT_VALUE) {
        return false;
      }

      var reached:Number = Main.Game.world.getQuestValue(kept.slot);
      if (isNaN(reached) || reached < 0) {
        return false;
      }

      if (reached < kept.value) {
        var packet:Object = {t: "xt", b: {r: -1, o: {cmd: "updateQuest", iIndex: kept.slot, iValue: kept.value}}};
        Main.sendClientPacket(JSON.stringify(packet), "json");
      }

      return true;
    }

    private static function inProgress(questId:int):Boolean {
      return Main.Game.world.isQuestInProgress(questId);
    }

    [BridgeExport]
    public static function isInProgress(questId:int):Boolean {
      return Player.hasAvatar() && inProgress(questId);
    }

    [BridgeExport]
    public static function isAvailable(questId:int):Boolean {
      var quest:Object = Player.hasAvatar() ? find(questId) : null;
      return quest != null && canAccept(quest);
    }

    [BridgeExport]
    public static function canComplete(questId:int):Boolean {
      var quest:Object = Player.hasAvatar() ? find(questId) : null;
      return quest != null && inProgress(questId) && maxTurnIns(quest) > 0;
    }

    [BridgeExport]
    public static function getMaxTurnIns(questId:int):int {
      var quest:Object = Player.hasAvatar() ? find(questId) : null;
      return quest ? maxTurnIns(quest) : 0;
    }

    // The server ignores a quest load sent too soon after the last one, so loads wait their turn here.
    // The client's quest log does nothing while a greedy window is open.
    [BridgeExport]
    public static function load(questIds:String, silent:Boolean):String {
      var game:Object = Main.Game;
      if (!silent && game.isGreedyModalInStack()) {
        return "blocked";
      }

      if (getTimer() - lastLoad < LOAD_SPACING) {
        return "wait";
      }

      lastLoad = getTimer();
      if (silent) {
        game.world.getQuests(questIds.split(","));
        return "sent";
      }

      closeQuestFrame(game);
      game.world.showQuests(questIds, "q");
      return "sent";
    }

    // A quest window that is still waiting for its quest data throws when closed, so it is removed instead.
    private static function closeQuestFrame(game:Object):void {
      var frame:Object = game.getInstanceFromModalStack("QFrameMC");
      if (!frame) {
        return;
      }

      try {
        frame.fClose();
      }
      catch (error:Error) {
        if (frame.parent) {
          frame.parent.removeChild(frame);
        }
      }
    }

    [BridgeExport]
    public static function accept(questId:int):Boolean {
      var quest:Object = Player.hasAvatar() ? find(questId) : null;
      if (!quest || inProgress(questId) || !canAccept(quest) || !ready("acceptQuest")) {
        return false;
      }

      Main.Game.world.acceptQuest(questId);
      return true;
    }

    [BridgeExport]
    public static function complete(questId:int, turnIns:int, rewardItemId:int):Boolean {
      return submit(questId, rewardItemId, turnIns) == "sent";
    }

    // A previous turn-in may have consumed some of the same items.
    [BridgeExport]
    public static function completeMax(questId:int, rewardItemId:int):String {
      return submit(questId, rewardItemId);
    }

    private static function submit(questId:int, rewardItemId:int, requested:* = null):String {
      var quest:Object = Player.hasAvatar() ? find(questId) : null;
      if (!quest || !inProgress(questId)) {
        return "ineligible";
      }

      var maximum:int = maxTurnIns(quest);
      var turnIns:int = requested === null ? maximum : int(requested);
      if (turnIns < 1 || turnIns > maximum) {
        return "ineligible";
      }

      var choices:Object = quest.oRewards ? quest.oRewards.itemsC : null;
      var choice:int = -1;
      if (choices != null) {
        for each (var item:Object in choices) {
          if (int(item.ItemID) == rewardItemId) {
            choice = rewardItemId;
          }
        }

        if (choice == -1) {
          return "blocked";
        }
      }

      if (!ready("tryQuestComplete")) {
        return "blocked";
      }

      Main.Game.world.tryQuestComplete(questId, choice, false, turnIns);
      return "sent";
    }

    [BridgeExport]
    public static function abandon(questId:int):Boolean {
      if (!isInProgress(questId)) {
        return false;
      }

      Main.Game.world.abandonQuest(questId);
      checkStatus();
      return true;
    }
  }
}
