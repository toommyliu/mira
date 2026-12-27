package mira.module {
	import flash.display.MovieClip;
	import flash.events.Event;
	import flash.utils.Dictionary;
	import flash.utils.getQualifiedClassName;

	import mira.Main;
	import mira.generated.EquipmentSlot;

	public class AnimationLimiter extends FrameEffect {
		private static const CATEGORY_COSMETIC:String = "cosmetic";
		private static const CATEGORY_MONSTER:String = "monster";
		private static const CATEGORY_WEAPON:String = "weapon";
		private static const CATEGORY_SELF_WEAPON:String = "selfWeapon";

		private var combatPending:Boolean;
		private var stoppedClips:Dictionary = new Dictionary(true);

		override protected function get needsFrames():Boolean {
			return enabled;
		}

		override protected function onToggle(game:*):void {
			if (running) {
				game.stage.addEventListener(Event.RENDER, onRender);
				game.sfc.addEventListener("onExtensionResponse", onPacket);
				reconcileAnimations(game);
			}
			else {
				game.stage.removeEventListener(Event.RENDER, onRender);
				game.sfc.removeEventListener("onExtensionResponse", onPacket);
				combatPending = false;
				if (!enabled) {
					restoreStoppedClips(game.litePreference.data);
					stoppedClips = new Dictionary(true);
				}
			}
		}

		override protected function onFrame(game:*):void {
			reconcileAnimations(game);
		}

		// Ruffle can deliver several combat packets after ENTER_FRAME and before the next draw.
		private function onPacket(event:*):void {
			if (combatPending || event.params.type != "json") {
				return;
			}

			var data:* = event.params.dataObj;
			var cmd:String = data ? data.cmd : null;
			var batch:Boolean = (cmd == "ct" || cmd == "cb") &&
				((data.anims && data.anims.length) || (data.a && data.a.length));
			if (batch || cmd == "anim" || cmd == "aura+" || cmd == "aura++") {
				combatPending = true;
				Main.Game.stage.invalidate();
			}
		}

		private function onRender(event:Event):void {
			if (combatPending) {
				reconcileAnimations(Main.Game, true);
			}
		}

		// AQW can flush its preferences at any time, including while the limiter is active.
		// Suppress effects on the live clips so the shared object always holds the user's options.
		private function reconcileAnimations(game:*, combatOnly:Boolean = false):void {
			combatPending = false;
			var world:* = game.world;
			if (!world || !world.myAvatar) {
				return;
			}
			for each (var monster:* in world.monsters) {
				stopMonster(monster, world);
			}

			for each (var avatar:* in world.avatars) {
				stopAvatar(avatar, world, combatOnly);
			}
		}

		private function removeAuraEffects(mc:*, world:*):void {
			if (mc.fx && mc.fx.numChildren) {
				world.removeAuraFX(mc, "all");
			}
		}

		private function stopMonster(monster:*, world:*):void {
			if (!monster || !monster.dataLeaf || monster.dataLeaf.strFrame != world.strFrame || !monster.pMC) {
				return;
			}

			removeAuraEffects(monster.pMC, world);
			var mc:MovieClip = null;
			try {
				mc = monster.pMC.getChildAt(1) as MovieClip;
			}
			catch (e:Error) {
				return;
			}

			if (!mc) {
				return;
			}

			stopOnce(mc, CATEGORY_MONSTER);
			if (monster.dataLeaf.intState > 0 && (mc.currentLabel != "Idle" || mc.isPlaying)) {
				try {
					mc.gotoAndStop("Idle");
				}
				catch (idleError:Error) {
				}
			}
		}

		private function stopAvatar(avatar:*, world:*, combatOnly:Boolean):void {
			if (!avatar || !avatar.objData || !avatar.pMC || !avatar.pMC.mcChar) {
				return;
			}

			var mc:* = avatar.pMC;
			removeAuraEffects(mc, world);
			// AvatarMC queues further casts until the current spell's frame script clears strl.
			var spell:Object = mc.spFX;
			if (spell && spell.strl !== "") {
				spell.strl = "";
				spell.avts = null;
				mc.clearSpFXQueue();
			}
			if (combatOnly) {
				return;
			}

			var weaponCategory:String = avatar.isMyAvatar ? CATEGORY_SELF_WEAPON : CATEGORY_WEAPON;
			try {
				stopClip(mc.mcChar.weapon.mcWeapon, weaponCategory);
				stopChildren(mc.mcChar.weapon.mcWeapon, weaponCategory);
				stopChildren(mc.mcChar.weapon, weaponCategory);
			}
			catch (weaponError:Error) {
			}

			try {
				stopChildren(mc.mcChar.weaponOff, weaponCategory);
			}
			catch (offhandError:Error) {
			}

			try {
				stopClip(mc.mcChar.head, CATEGORY_COSMETIC);
				stopChildren(mc.mcChar.head.helm, CATEGORY_COSMETIC);
			}
			catch (headError:Error) {
			}

			try {
				stopClip(mc.mcChar.cape, CATEGORY_COSMETIC);
				stopChildren(mc.mcChar.cape, CATEGORY_COSMETIC);
			}
			catch (capeError:Error) {
			}

			try {
				stopClip(avatar.petMC, CATEGORY_COSMETIC);
				stopChildren(avatar.petMC, CATEGORY_COSMETIC);
			}
			catch (petError:Error) {
			}

			if (hasGroundItem(avatar)) {
				try {
					stopClip(mc.cShadow, CATEGORY_COSMETIC);
					stopChildren(mc.cShadow, CATEGORY_COSMETIC);
				}
				catch (groundError:Error) {
				}
			}
		}

		private function hasGroundItem(avatar:*):Boolean {
			try {
				return Boolean(avatar.getItemByEquipSlot(EquipmentSlot.MISC));
			}
			catch (e:Error) {
				return false;
			}

			return false;
		}

		private function stopClip(value:*, category:String):void {
			var clip:MovieClip = value as MovieClip;
			if (clip) {
				stopOnce(clip, category);
			}
		}

		private function stopChildren(value:*, category:String):void {
			var clip:MovieClip = value as MovieClip;
			if (!clip) {
				return;
			}

			for (var i:int = 0; i < clip.numChildren; i++) {
				stopClip(clip.getChildAt(i), category);
			}
		}

		private function stopOnce(clip:MovieClip, category:String):void {
			if (!clip || stoppedClips[clip]) {
				return;
			}

			if (getQualifiedClassName(clip).indexOf("Display") != -1) {
				return;
			}

			stoppedClips[clip] = category;
			try {
				clip.gotoAndStop(0);
			}
			catch (stopError:Error) {
			}

			for (var i:int = 0; i < clip.numChildren; i++) {
				var child:MovieClip = clip.getChildAt(i) as MovieClip;
				if (child) {
					stopOnce(child, category);
				}
			}
		}

		private function restoreStoppedClips(data:Object):void {
			for (var key:* in stoppedClips) {
				var clip:MovieClip = key as MovieClip;
				var category:String = String(stoppedClips[key]);
				if (!clip || !shouldResumeCategory(category, data)) {
					continue;
				}

				try {
					clip.gotoAndPlay(0);
				}
				catch (playError:Error) {
				}
			}
		}

		private function shouldResumeCategory(category:String, data:Object):Boolean {
			if (category == CATEGORY_MONSTER) {
				return !data.bDisMonAnim;
			}

			if (category == CATEGORY_WEAPON || category == CATEGORY_SELF_WEAPON) {
				return !data.bDisWepAnim || (category == CATEGORY_SELF_WEAPON && data.dOptions && data.dOptions.wepSelf);
			}

			return true;
		}
	}
}
