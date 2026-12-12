package mira.game {
  import mira.Main;
  import flash.utils.getTimer;

  [BridgeNamespace("quests")]
  public class Quests {
    private static const CHOICE:Object = {key: "itemsC", kind: "choice", iType: 2};
    private static const REWARD_GROUPS:Array = [
      {key: "itemsS", kind: "guaranteed", iType: 0},
      CHOICE,
      {key: "itemsR", kind: "roll", iType: 1},
      {key: "itemsrand", kind: "random", iType: 3}
    ];
    private static const MAX_TURN_INS:int = 250;
    private static const LOAD_SPACING:int = 1500;
    // World.updateValue stores a slot as one base-36 digit and writes 0 for any other value.
    private static const MAX_SLOT_VALUE:int = 35;

    private static var lastLoad:int = -LOAD_SPACING;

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

    private static function requirementName(quest:Object, need:Object):String {
      var item:Object = quest.oItems ? quest.oItems[need.ItemID] : null;
      if (!item && quest.oReqd) {
        item = quest.oReqd[need.ItemID];
      }
      return item && item.sName ? item.sName : need.sName;
    }

    private static function requirements(quest:Object):Array {
      var rows:Array = [];
      for each (var need:Object in quest.turnin) {
        if (need) {
          rows.push({itemId: need.ItemID, name: requirementName(quest, need), quantity: need.iQty});
        }
      }

      return rows;
    }

    private static function rewardGroup(quest:Object, group:Object):Object {
      if (quest.oRewards && quest.oRewards[group.key] != null) {
        return quest.oRewards[group.key];
      }

      var entries:Array;
      for each (var reward:Object in quest.reward) {
        if (reward && reward.iType == group.iType && positiveInteger(reward.ItemID)) {
          if (!entries) {
            entries = [];
          }
          entries.push(reward);
        }
      }
      return entries;
    }

    private static function rewards(quest:Object):Array {
      var rows:Array = [];
      for each (var group:Object in REWARD_GROUPS) {
        var items:Array = [];
        for each (var item:Object in rewardGroup(quest, group)) {
          if (item && positiveInteger(item.ItemID)) {
            items.push(item);
          }
        }

        for each (item in items) {
          var quantity:* = item.iQty;
          var chance:* = item.DropChance != null ? item.DropChance : item.iRate;
          for each (var rate:Object in quest.reward) {
            if (rate && rate.ItemID == item.ItemID && (rate.iType == null || rate.iType == group.iType)
                && (quantity == null || quantity == rate.iQty)) {
              quantity = rate.iQty;
              if (rate.iRate != null) {
                chance = rate.iRate;
              }
            }
          }

          rows.push({
            itemId: item.ItemID,
            name: item.sName,
            quantity: quantity,
            maxStack: item.iStk,
            kind: group.kind,
            dropChance: group.kind == "random" ? 100 / items.length : chance == null ? 100 : Number(chance)
          });
        }
      }
      return rows;
    }

    [BridgeIgnore]
    public static function row(quest:Object, key:int = 0):Object {
      var kept:Object = record(quest);
      return {
        id: quest.QuestID == null && quest.sName ? key : quest.QuestID,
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

    private static function done(quest:Object):Boolean {
      return quest.bOnce == 1 && (quest.iSlot < 0 || Main.Game.world.getQuestValue(quest.iSlot) >= quest.iValue);
    }

    // Mirrors the quest window's accept button and the quests its list hides, without message boxes.
    private static function canAccept(quest:Object):Boolean {
      var world:Object = Main.Game.world;
      if (done(quest)) {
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
        if (!need || !positiveInteger(need.ItemID) || !positiveInteger(need.iQty)) {
          return 0;
        }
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
      return quest ? row(quest, questId) : null;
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

    private static function positiveInteger(id:*):Boolean {
      return (id is Number || id is String) && id > 0 && id == int(id);
    }

    [BridgeExport]
    public static function getDropItems(questIds:Array, includeRewards:Boolean, includeRequirements:Boolean):Array {
      var items:Array = [];
      for each (var id:int in questIds) {
        var quest:Object = find(id);
        if (!quest || (quest.QuestID != null && quest.QuestID != id)) {
          items.push(null);
          continue;
        }
        if (includeRewards) {
          for each (var group:Object in REWARD_GROUPS) {
            for each (var reward:Object in rewardGroup(quest, group)) {
              items.push(reward && positiveInteger(reward.ItemID) ? [int(reward.ItemID), reward.sName] : null);
            }
          }
          for each (var raw:Object in quest.reward) {
            if (!raw || !positiveInteger(raw.ItemID)) {
              items.push(null);
            }
          }
        }
        if (includeRequirements) {
          for each (var need:Object in quest.turnin) {
            items.push(need && positiveInteger(need.ItemID) ? [int(need.ItemID), requirementName(quest, need)] : null);
          }
        }
      }
      return items;
    }

    private static function needsRewardChoice(quest:Object):Boolean {
      for each (var item:Object in rewardGroup(quest, CHOICE)) {
        if (item && positiveInteger(item.ItemID)) {
          return true;
        }
      }
      return false;
    }

    // World.showQuestList and getApop can evict a dynamic definition without a packet.
    private static function waitingFor(quest:Object, id:int):Array {
      if (quest.strDynamic != null || quest.QuestID != id || !(quest.turnin is Array)) {
        return null;
      }
      var ids:Array = [id];
      for each (var need:Object in quest.turnin) {
        if (!need || !positiveInteger(need.ItemID) || !positiveInteger(need.iQty)) {
          return null;
        }
        ids.push(int(need.ItemID));
      }
      return ids.length == quest.turnin.length + 1 && ids.length > 1 ? ids : null;
    }

    [BridgeExport]
    public static function getEligibility(questIds:Array):Array {
      var rows:Array = [];
      for (var index:int = 0; index < questIds.length; index++) {
        var id:int = questIds[index];
        var quest:Object = find(id);
        if (!quest) {
          rows.push({id: id, action: "load"});
        }
        else if (isInProgress(id)) {
          if (maxTurnIns(quest) > 0) {
            rows.push({id: id, action: "complete", needsChoice: needsRewardChoice(quest)});
          }
          else {
            rows.push(waitingFor(quest, id));
          }
        }
        else if (canAccept(quest)) {
          rows.push({id: id, action: "accept"});
        }
      }
      return rows;
    }

    private static function questRows(acceptedOnly:Boolean):Array {
      var rows:Array = [];
      var tree:Object = Main.Game.world.questTree;
      for (var key:String in tree) {
        var quest:Object = tree[key];
        if (quest && (!acceptedOnly || quest.status != null)) {
          rows.push(row(quest, int(key)));
        }
      }
      return rows;
    }

    [BridgeExport]
    public static function getAccepted():Array {
      return questRows(true);
    }

    [BridgeExport]
    public static function getLoaded():Array {
      return questRows(false);
    }

    private static function status(quest:Object):String {
      if (quest.status != null) {
        return "inProgress";
      }

      if (done(quest)) {
        return "done";
      }

      if (waitingForReset(quest)) {
        return "waitingForReset";
      }

      return canAccept(quest) ? "available" : "locked";
    }

    private static function waitingForReset(quest:Object):Boolean {
      return quest.sField != null && Main.Game.world.getAchievement(quest.sField, quest.iIndex) != 0;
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

    [BridgeExport]
    public static function isInProgress(questId:int):Boolean {
      return Main.Game.world.isQuestInProgress(questId);
    }

    [BridgeExport]
    public static function isAvailable(questId:int):Boolean {
      var quest:Object = find(questId);
      return quest != null && canAccept(quest);
    }

    [BridgeExport]
    public static function canComplete(questId:int):Boolean {
      var quest:Object = find(questId);
      return quest != null && isInProgress(questId) && maxTurnIns(quest) > 0;
    }

    [BridgeExport]
    public static function getMaxTurnIns(questId:int):int {
      var quest:Object = find(questId);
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
      var quest:Object = find(questId);
      if (!quest || isInProgress(questId) || !canAccept(quest) || !ready("acceptQuest")) {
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
      var quest:Object = find(questId);
      if (!quest || !isInProgress(questId)) {
        return "ineligible";
      }

      var maximum:int = maxTurnIns(quest);
      var turnIns:int = requested === null ? maximum : int(requested);
      if (turnIns < 1 || turnIns > maximum) {
        return "ineligible";
      }

      var choices:Object = rewardGroup(quest, CHOICE);
      var choice:int = -1;
      if (choices != null) {
        for each (var item:Object in choices) {
          if (item && positiveInteger(item.ItemID) && int(item.ItemID) == rewardItemId) {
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
      return true;
    }
  }
}
